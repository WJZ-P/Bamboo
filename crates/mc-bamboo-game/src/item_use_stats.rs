//! 玩家身上的统计：官方 `ServerPlayer.awardStat` / `resetStat` 的入口。计数本身在
//! [`StatsCounter`](crate::stats::StatsCounter) 里。
//!
//! A player's statistics: the entry points of official `ServerPlayer.awardStat` /
//! `resetStat`. The counters themselves live in
//! [`StatsCounter`](crate::stats::StatsCounter).
//!
//! 每次加统计还要照官方 `ServerPlayer.awardStat` / `resetStat` 改计分板上用这项统计
//! 当准则的目标。计分板在主控上，所以这里先按顺序记下来，玩家这一刻的末尾由
//! [`tick_criteria`](crate::scoreboard::tick_criteria) 一起交给主控。
//!
//! Every award also has to change the scoreboard objectives that use the stat as their
//! criterion, as official `ServerPlayer.awardStat` / `resetStat` do. The scoreboard lives
//! on the master, so the changes are recorded here in order and handed over at the end of
//! the player's tick by [`tick_criteria`](crate::scoreboard::tick_criteria).

use crate::{
    inbound::PlayerId,
    region::Region,
    stats::{Stat, StatKind, StatsCounter},
};

/// 一项计分板准则，名字到交给主控时才拼出来。
///
/// One scoreboard criterion. The name is built only when the change is handed to the master.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ScoreKey {
    /// 统计类准则，名字是官方 `Stat.buildName`（`minecraft.used:minecraft.bow` 等）。
    ///
    /// A stat criterion named by official `Stat.buildName` (`minecraft.used:minecraft.bow`
    /// and so on).
    Stat(Stat),
    /// `deathCount`、`playerKillCount`、`totalKillCount`。
    Named(&'static str),
    /// 官方 `ServerPlayer.handleTeamKill`：准则是 `prefix` 加上 `of` 所在队伍的颜色名。
    /// 队伍在主控上查，`of` 没有队伍或者队伍没有颜色时什么都不做。
    ///
    /// Official `ServerPlayer.handleTeamKill`: the criterion is `prefix` plus the colour
    /// of the team `of` belongs to. The master looks the team up; nothing happens when
    /// `of` has no team or the team has no colour.
    Team { prefix: &'static str, of: String },
}

impl ScoreKey {
    /// 准则名。统计类的照官方 `Stat.buildName`。
    ///
    /// The criterion name; stat criteria follow official `Stat.buildName`.
    pub(crate) fn criterion(&self, team_color: impl Fn(&str) -> Option<u8>) -> Option<String> {
        match self {
            Self::Stat(stat) => stat.criterion(),
            Self::Named(name) => Some((*name).to_owned()),
            Self::Team { prefix, of } => {
                let color = mc_bamboo_command::TeamColorId(team_color(of)?);
                Some(format!("{prefix}{}", color.name()))
            }
        }
    }
}

/// 官方 `ScoreAccess.add` 或 `ScoreAccess.reset`（后者是 `set(0)`）。
///
/// Official `ScoreAccess.add` or `ScoreAccess.reset` (the latter is `set(0)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScoreChange {
    Add(i32),
    Reset,
}

#[derive(Debug, Default)]
pub(crate) struct ItemUseStats {
    /// 这一刻还没交给主控的计分板变化，按发生顺序。
    ///
    /// This tick's scoreboard changes not yet handed to the master, in order.
    scores: Vec<(ScoreKey, ScoreChange)>,
    /// 官方 `ServerStatsCounter`：累计值、存档内容和待发给客户端的脏项。
    ///
    /// Official `ServerStatsCounter`: cumulative values, the save content and the dirty
    /// entries still to be sent to the client.
    pub(crate) counter: StatsCounter,
}

impl ItemUseStats {
    /// 官方 `ServerPlayer.awardStat(stat, count)`：`StatsCounter.increment`，再给用这项
    /// 统计当准则的计分板目标 `add(count)`。
    ///
    /// Official `ServerPlayer.awardStat(stat, count)`: `StatsCounter.increment`, then
    /// `add(count)` on every scoreboard objective that uses the stat as its criterion.
    pub(crate) fn award(&mut self, stat: Stat, count: i32) {
        self.counter.increment(stat, count);
        self.score(ScoreKey::Stat(stat), ScoreChange::Add(count));
    }

    /// 官方 `ServerPlayer.resetStat`：统计清零，计分板上对应的分数也 `reset`。
    ///
    /// Official `ServerPlayer.resetStat`: zero the stat and `reset` the matching scores.
    pub(crate) fn reset(&mut self, stat: Stat) {
        self.counter.set(stat, 0);
        self.score(ScoreKey::Stat(stat), ScoreChange::Reset);
    }

    /// 读累计值，不清除待同步的标记。
    ///
    /// Read cumulative values without clearing flags for client updates.
    #[cfg(any(test, feature = "oracle-samples"))]
    pub(crate) fn item_used(&self, item: i32) -> i32 {
        self.counter.get(Stat::new(StatKind::Used, item))
    }

    /// `Stats.CUSTOM`，未累计的条目默认是零。
    ///
    /// `Stats.CUSTOM`: counters that have not been incremented default to zero.
    pub(crate) fn custom(&self, stat: i32) -> i32 {
        self.counter.get(Stat::custom(stat))
    }

    /// 增加自定义统计。
    /// Increment a custom statistic.
    pub(crate) fn award_custom(&mut self, stat: i32, count: i32) {
        self.award(Stat::custom(stat), count);
    }

    /// 官方 `resetStat(Stats.CUSTOM.get(stat))`。
    ///
    /// Official `resetStat(Stats.CUSTOM.get(stat))`.
    pub(crate) fn reset_custom(&mut self, stat: i32) {
        self.reset(Stat::custom(stat));
    }

    /// 记一条计分板变化，不动统计本身。
    ///
    /// Record one scoreboard change without touching the stat itself.
    pub(crate) fn score(&mut self, key: ScoreKey, change: ScoreChange) {
        self.scores.push((key, change));
    }

    /// 取走这一刻攒下的计分板变化。
    ///
    /// Take this tick's recorded scoreboard changes.
    pub(crate) fn take_scores(&mut self) -> Vec<(ScoreKey, ScoreChange)> {
        std::mem::take(&mut self.scores)
    }

    /// 没有目标用统计类准则时丢掉这一刻攒下的变化，留着已分配的空间。
    ///
    /// Drop this tick's recorded changes while no objective uses a stat criterion,
    /// keeping the allocation.
    pub(crate) fn clear_scores(&mut self) {
        self.scores.clear();
    }

    #[cfg(feature = "oracle-samples")]
    /// 当前累计值（物品 ID 升序），对拍里比较 `ITEM_USED` 用；不清脏标记。
    ///
    /// Current cumulative values (item id order) for oracle comparison; does
    /// not clear the dirty flags.
    pub(crate) fn values(&self) -> Vec<(i32, i32)> {
        self.counter
            .entries()
            .filter(|(stat, _)| stat.kind == StatKind::Used)
            .map(|(stat, value)| (stat.id, value))
            .collect()
    }

    /// `ITEM_USED` 里变过的项（物品 ID 升序），清掉它们的脏标记。测试和对拍用。
    ///
    /// The changed `ITEM_USED` entries (item id order), clearing their dirty flags. For
    /// tests and oracles.
    #[cfg(any(test, feature = "oracle-samples"))]
    pub(crate) fn take_dirty(&mut self) -> Vec<(i32, i32)> {
        self.counter.take_dirty_of(StatKind::Used)
    }
}

/// 官方 `ServerPlayer.awardStat(stat, count)`，玩家不在时什么都不做。
///
/// Official `ServerPlayer.awardStat(stat, count)`; a no-op when the player is gone.
pub(crate) fn award_stat(region: &mut Region, id: PlayerId, stat: Stat, count: i32) {
    if let Some(player) = region.players.get_mut(&id) {
        player.item_use_stats.award(stat, count);
    }
}

/// `player.awardStat(Stats.ITEM_USED.get(item))`。
pub(crate) fn award(region: &mut Region, id: PlayerId, item: i32) {
    award_stat(region, id, Stat::new(StatKind::Used, item), 1);
}

/// `Player.damageStatsAndHearts` 的
/// `awardStat(Stats.DAMAGE_DEALT, Math.round(actualDamage * 10.0F))`：值可能是 0，
/// 但官方照样把这一项标脏并发出去。
///
/// `Player.damageStatsAndHearts`'s
/// `awardStat(Stats.DAMAGE_DEALT, Math.round(actualDamage * 10.0F))`: the value
/// may be 0, yet vanilla still marks the stat dirty and sends it.
pub(crate) fn award_damage_dealt(region: &mut Region, id: PlayerId, count: i32) {
    award_custom(
        region,
        id,
        mc_bamboo_data::registries::custom_stat::DAMAGE_DEALT,
        count,
    );
}

/// `Player.awardStat(Identifier, count)`：自定义统计，`count` 是增量。
///
/// `Player.awardStat(Identifier, count)`: a custom stat; `count` is the increment.
pub(crate) fn award_custom(region: &mut Region, id: PlayerId, stat: i32, count: i32) {
    award_stat(region, id, Stat::custom(stat), count);
}
