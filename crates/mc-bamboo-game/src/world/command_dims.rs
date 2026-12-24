//! 主控执行命令时借来的几个维度（多维度设计稿第 10 节）。
//!
//! 只有主世界有岛时和以前完全一样（[`World::on_master`]，全部玩家借到发起人的岛上）。下界、
//! 末地也有岛时，每个维度各借一份 `Region`：发起人的维度用发起人的岛，别的维度用那个维度
//! 编号最小的停放着的岛；要拼岛的命令（`Borrow::World` / `Islands`）把每个维度的岛各自拼成
//! 一个（不同维度的岛永不合并）。玩家借到**各自维度**的那一份里，所以选择器、传送、死亡
//! 都在玩家真正所在的维度上发生。
//!
//! 给「不在这一份里的玩家」的投递（全服广播、给 OP 的反馈、`/execute in` 换了维度以后给
//! 来源的反馈）用岛之间现成的延后投递收集（`Links::begin_fan_out`）：每一份都把别的维度的
//! 玩家和不在主控手里的岛上的玩家当成不在场，命令做完以后把收集到的投递交给别的维度的那几
//! 份当场执行，再照旧抄给不在主控手里的岛。
//!
//! The dimensions the master lends a command (dimension design section 10). With islands
//! only in the overworld this is exactly [`World::on_master`] (every player lent to the
//! sender's island). Once the nether or the end has islands too, each dimension lends one
//! `Region`: the sender's island for the sender's dimension, the lowest parked island for
//! the others; commands that join islands (`Borrow::World` / `Islands`) join each
//! dimension's islands separately (islands of different dimensions never merge). Players
//! are lent into their **own** dimension's share, so selectors, teleports and deaths
//! happen where the player really is. Deliveries for players outside a share (server-wide
//! broadcasts, feedback to ops, feedback to a source after `/execute in`) use the existing
//! deferred delivery between islands (`Links::begin_fan_out`): every share treats the
//! players of the other dimensions and of islands away from the master as absent, and
//! after the command the collected deliveries run on the other dimensions' shares at once
//! and are copied to the away islands as before.

use std::collections::BTreeSet;

use mc_bamboo_core::DimId;
use mc_bamboo_world::director::RegionId;

use super::World;
use crate::{
    command::CommandWorld,
    global::Global,
    global_port::{GlobalEffect, GlobalPort, Reach},
    inbound::PlayerId,
    island::{Borrow, BorrowClass, dim_of},
};

impl World {
    /// 主控在维度齐全的世界上执行一条命令（见模块说明）。`into` 是发起人的岛（控制台是家岛），
    /// 它的维度就是命令开始时的当前维度。
    ///
    /// The master runs a command on every dimension (see the module docs). `into` is the
    /// sender's island (home for the console); its dimension is the command's starting
    /// dimension.
    pub(super) fn on_master_world<R>(
        &mut self,
        into: RegionId,
        borrow: Borrow,
        work: impl FnOnce(&mut Global, &mut CommandWorld<'_>) -> R,
    ) -> R {
        if !self.islands.several()
            || !self
                .master
                .global
                .packs
                .data
                .advancements
                .has_reward_functions()
        {
            return self.borrow_command_world(into, borrow, work);
        }
        let full =
            self.islands.all_parked() && matches!(borrow, Borrow::World(_) | Borrow::Seats(_));
        let result = crate::advancement_rewards::with_full_world(full, || {
            self.borrow_command_world(into, borrow, work)
        });
        let pending: Vec<_> = self
            .islands
            .parked()
            .filter(|island| !island.region.remote_advancements.is_empty())
            .map(|island| island.id)
            .collect();
        for id in pending {
            self.route_remote_advancements(id);
        }
        result
    }

    fn borrow_command_world<R>(
        &mut self,
        into: RegionId,
        borrow: Borrow,
        work: impl FnOnce(&mut Global, &mut CommandWorld<'_>) -> R,
    ) -> R {
        if !self.islands.several() {
            return self.on_master(into, borrow, |global, region| {
                work(global, &mut CommandWorld::single(region))
            });
        }
        #[cfg(test)]
        let borrow = match borrow {
            Borrow::Seats(_) if self.islands.world_view_off => Borrow::All,
            Borrow::Seats(class) if self.islands.borrow_all_islands => Borrow::World(class),
            // 全拼的那一份不信规划：该看全部岛的命令被当成只碰玩家时，两边才对不上。
            // The fully joined side does not trust the plan, so that a command wrongly planned as
            // player-only shows up as a difference.
            Borrow::All if self.islands.borrow_all_islands => Borrow::World(BorrowClass::Other),
            borrow => borrow,
        };
        if let Borrow::Seats(class) = borrow {
            return self.with_seated_world(into, class, work);
        }
        if !self.islands.spans_dimensions() || matches!(borrow, Borrow::All) {
            // 只有一个维度有岛，或者只碰玩家的命令（规划给的是 `Borrow::All`）：照旧把全部
            // 玩家借到发起人的岛上；别的维度的玩家记下真正的维度，限定世界的选择器按它筛。
            // Islands in one dimension only, or a player-only command (planned as
            // `Borrow::All`): lend every player to the sender's island as before, noting
            // the real dimension of the others for world-limited selectors.
            let dim = dim_of(into);
            let foreign: std::collections::BTreeMap<PlayerId, DimId> = self
                .islands
                .parked()
                .filter(|island| dim_of(island.id) != dim)
                .flat_map(|island| {
                    let other = dim_of(island.id);
                    island.region.players.keys().map(move |&id| (id, other))
                })
                .collect();
            return self.on_master(into, borrow, |global, region| {
                let mut world = CommandWorld::single_with_foreign(region, foreign);
                let out = work(global, &mut world);
                world.gather_strays();
                out
            });
        }
        let away = self.islands.away_ids();
        let has_credits = !self.master.dim_transits.credits.is_empty();
        let mut absent = self.islands.away_players();
        if has_credits {
            absent.extend(self.master.dim_transits.credits.player_ids());
        }
        let joins = matches!(borrow, Borrow::World(_) | Borrow::Islands(..));
        let ((out, items), reps) = self.islands.with_command_regions(into, &borrow, |world| {
            world.begin_collecting(absent);
            let out = work(&mut self.master.global, world);
            world.gather_strays();
            (out, world.finish_collecting())
        });
        self.publish_global();
        for rep in reps {
            if joins {
                self.handoff_moved_entities(rep);
            } else {
                self.move_stray_entities(rep);
            }
        }
        if has_credits {
            self.master.dim_transits.credits.apply_fan_out(&items);
        }
        if !away.is_empty() {
            self.post_fan_out(&away, items);
        }
        out
    }

    /// 全部岛坐着、谁也不先拼地执行一条命令（[`crate::island::Seats`]，计划 4.5.1）。
    ///
    /// Run a command with every island seated and none joined up front
    /// ([`crate::island::Seats`], plan 4.5.1).
    fn with_seated_world<R>(
        &mut self,
        into: RegionId,
        class: BorrowClass,
        work: impl FnOnce(&mut Global, &mut CommandWorld<'_>) -> R,
    ) -> R {
        let has_credits = !self.master.dim_transits.credits.is_empty();
        let absent = if has_credits {
            self.master.dim_transits.credits.player_ids()
        } else {
            BTreeSet::new()
        };
        let collect = has_credits || self.islands.spans_dimensions();
        let global = &mut self.master.global;
        let mut items = Vec::new();
        let mut worked = std::time::Duration::ZERO;
        let (out, visited) = self.islands.with_seats(into, |world| {
            if collect {
                world.begin_collecting(absent);
            }
            let began = std::time::Instant::now();
            let out = work(global, world);
            world.gather_strays();
            worked = began.elapsed();
            if collect {
                items = world.finish_collecting();
            }
            out
        });
        let joins = (visited.joined > 0).then_some((visited.joining, visited.dividing));
        self.record_borrow(
            class,
            visited.islands.len(),
            visited.everything,
            joins,
            worked.saturating_sub(visited.joining),
        );
        self.publish_global();
        for &id in &visited.islands {
            self.handoff_moved_entities(id);
        }
        if has_credits {
            self.master.dim_transits.credits.apply_fan_out(&items);
        }
        out
    }

    /// 主控按提交顺序落地岛交回的全局改动（`global_port::apply_all`）。里面有岛上的函数排给
    /// 别的维度的命令（`/execute in … run …` 在岛线程上碰到没有借到的维度，交给主控）时，在
    /// 借了各个维度的世界上落地；否则照旧只借玩家。
    ///
    /// The master lands an island's handed-back global changes in submission order
    /// (`global_port::apply_all`). When they include commands an island's functions queued
    /// for another dimension (`/execute in … run …` reaching a dimension the island thread
    /// did not have), they land on a world lending every dimension; otherwise only players
    /// are lent, as before.
    pub(super) fn land_effects(&mut self, id: RegionId, effects: Vec<GlobalEffect>) {
        if self.plugins.is_some()
            && self.hybrid()
            && !self.islands.all_parked()
            && effects.iter().any(|effect| matches!(effect, GlobalEffect::PluginScoreboard(edit) if edit.needs_live_members()))
        {
            self.run_or_hold(Box::new(move |world| {
                let Some(home) = world.islands.template() else { return };
                let id = if world.islands.is_parked(id) { id } else { home };
                world.land_effects(id, effects);
            }));
            return;
        }
        if self.wants_whole_world(&effects) {
            self.run_or_hold(Box::new(move |world| {
                let whole = Borrow::World(BorrowClass::Other);
                world.on_master_world(id, whole, |global, world| {
                    crate::global_port::apply_all(global, world, effects);
                });
            }));
            return;
        }
        if self.lands_across(id, &effects) {
            // 不拼岛（混合驱动下别的岛可能不在主控手里）：每个维度借编号最小的那个停放着的岛，
            // 别的岛上的方块在这条命令看来没加载。
            // No joining (under the hybrid drive other islands may be away): each
            // dimension lends its lowest parked island, and blocks on other islands look
            // unloaded to the command.
            let only = Borrow::Islands(BTreeSet::from([id]), BorrowClass::Other);
            self.on_master_world(id, only, |global, world| {
                crate::global_port::apply_all(global, world, effects);
            });
            return;
        }
        let borrow = match self.islands.get(id) {
            Some(island) => borrow_for(&effects, &island.region),
            None => Borrow::All,
        };
        self.on_master(id, borrow, |global, region| {
            crate::global_port::apply_all(global, &mut CommandWorld::single(region), effects);
        });
    }

    /// 里面有没有岛上的函数、命令方块交来的、要整个世界的插件命令。
    ///
    /// Whether an island's functions or command blocks handed over a plugin command that needs the
    /// whole world.
    fn wants_whole_world(&self, effects: &[GlobalEffect]) -> bool {
        let Some(session) = &self.plugins else {
            return false;
        };
        let Some(commands) = session.commands.as_deref() else {
            return false;
        };
        effects.iter().any(|effect| {
            matches!(effect, GlobalEffect::Deferred { command, .. }
                if crate::command::needs_world(commands, &session.hooks, command.parsed()))
        })
    }

    /// 这批改动里有命令要在别的维度上落地。
    ///
    /// Whether this batch has commands that land in another dimension.
    fn lands_across(&self, id: RegionId, effects: &[GlobalEffect]) -> bool {
        let dim = dim_of(id);
        self.islands.several()
            && self.islands.spans_dimensions()
            && effects.iter().any(|effect| {
                matches!(effect, GlobalEffect::Deferred { bound, .. }
                    if bound.source.dim.is_some_and(|other| other != dim))
            })
    }

    /// 这批改动落地时别的岛一个玩家都不用动（[`Borrow::Nobody`]）。
    ///
    /// Whether landing this batch moves no player of another island ([`Borrow::Nobody`]).
    pub(super) fn lands_alone(&self, id: RegionId, effects: &[GlobalEffect]) -> bool {
        #[cfg(test)]
        if self.islands.always_borrow {
            return false;
        }
        self.islands.several()
            && !self.lands_across(id, effects)
            && self
                .islands
                .get(id)
                .is_some_and(|island| matches!(borrow_for(effects, &island.region), Borrow::Nobody))
    }

    /// [`World::with_players`] 的命令版：只有一个岛时经岛的端口，否则经
    /// [`Self::on_master_world`] 用直接端口当场执行。
    ///
    /// The command form of [`World::with_players`]: through the island's port with one
    /// island, otherwise at once on the direct port through [`Self::on_master_world`].
    pub(super) fn with_players_world(
        &mut self,
        island: RegionId,
        borrow: Borrow,
        work: impl FnOnce(&mut GlobalPort<'_>, &mut CommandWorld<'_>),
    ) {
        if !self.islands.several() && self.master.dim_transits.credits.is_empty() {
            let (mut port, region) = self.island_port(island);
            work(&mut port, &mut CommandWorld::single(region));
            return;
        }
        self.on_master_world(island, borrow, |global, world| {
            let mut port = GlobalPort::Direct(global);
            work(&mut port, world);
        });
    }
}

/// 这批改动落地时要借谁：只要有一条要看别的岛上的玩家就全借。
///
/// Whom landing this batch borrows: everyone as soon as one change looks at players of
/// other islands.
fn borrow_for(effects: &[GlobalEffect], region: &crate::region::Region) -> Borrow {
    match effects.iter().map(|effect| effect.reach(region)).max() {
        Some(Reach::Players) => Borrow::All,
        Some(Reach::Links) => Borrow::Nobody,
        Some(Reach::Island) | None => Borrow::PlayersOf(Vec::new()),
    }
}

impl crate::island::Islands {
    /// 命令与读盘文字共用主控现有的按维度借岛、归还流程。
    ///
    /// Lend and return each dimension's regions for commands and disk text resolution.
    pub(crate) fn with_command_regions<R>(
        &mut self,
        into: RegionId,
        borrow: &Borrow,
        work: impl FnOnce(&mut CommandWorld<'_>) -> R,
    ) -> (R, Vec<RegionId>) {
        let dim = dim_of(into);
        let parked = self.parked_ids();
        // 每个维度一个代表岛：发起人的维度是 `into`，别的维度取编号最小的停放着的岛。
        // One island per dimension: `into` for the sender's dimension, the lowest parked
        // island elsewhere.
        let mut reps = vec![into];
        for other in DimId::ALL.into_iter().filter(|&other| other != dim) {
            if let Some(&first) = parked.iter().find(|&&id| dim_of(id) == other) {
                reps.push(first);
            }
        }
        reps.sort_unstable();
        // 要拼岛的命令在每个维度各拼一次（不同维度的岛永不合并）。按需借（`Borrow::Islands`）
        // 时每个维度只拼规划出来的那几个岛和代表岛：规划器的方块盒和选择器候选本来就按全部
        // 停放的岛算，别的维度没用到的岛不拼；全拼兜底（`Borrow::World`）时每个维度整个拼上。
        // 下界、末地现在各只有一个岛，只有发起人不在主世界时主世界才可能要拼。
        // Commands that join islands join once per dimension (islands of different
        // dimensions never merge). Planned borrowing (`Borrow::Islands`) joins only the
        // planned islands of each dimension plus its representative: the planner's block
        // boxes and selector candidates already span every parked island, so islands of
        // other dimensions the command does not touch stay out; the full-join fallback
        // (`Borrow::World`) joins each dimension whole. The nether and the end hold one
        // island each today, so only the overworld may need joining when the sender is
        // elsewhere.
        let joins = matches!(borrow, Borrow::World(_) | Borrow::Islands(..));
        let mut unified = Vec::new();
        if joins {
            for &rep in &reps {
                let here = dim_of(rep);
                let set: BTreeSet<RegionId> = match borrow {
                    Borrow::Islands(ids, _) => ids
                        .iter()
                        .copied()
                        .filter(|&id| dim_of(id) == here)
                        .chain([rep])
                        .collect(),
                    _ => parked
                        .iter()
                        .copied()
                        .filter(|&id| dim_of(id) == here)
                        .collect(),
                };
                unified.push((rep, self.unify_subset(rep, &set)));
            }
        }
        let gathered: Vec<_> = reps
            .iter()
            .map(|&rep| (rep, self.gather_dim(rep)))
            .collect();
        let out = work(&mut CommandWorld::lent(self.regions_mut(&reps), dim));
        for (rep, gathered) in gathered {
            self.scatter(rep, gathered);
        }
        for (rep, unified) in unified {
            self.divide(rep, unified);
        }
        (out, reps)
    }
}
