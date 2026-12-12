//! 官方 `ServerStatsCounter`：一名玩家的全部统计，定长表按注册表 ID 直接下标。
//!
//! 官方用 `Object2IntMap<Stat<?>>`，`Stat` 的哈希是名字字符串的哈希。统计在热路径上
//! （每刻的移动距离和时间），这里每种统计类型一张按注册表 ID 下标的表，再配两张位图：
//! `present` 记这一项在不在官方那张映射里（清零过的统计值是 0 但仍然在，存档和进服
//! 时的 `markAllDirty` 都看它），`dirty` 记下次 `sendStats` 要不要发。
//!
//! Official `ServerStatsCounter`: every statistic of one player, in fixed tables indexed
//! by registry id.
//!
//! Official keeps an `Object2IntMap<Stat<?>>` whose keys hash by their name string.
//! Stats sit on a hot path (per-tick distances and timers), so each stat type gets one
//! table indexed by registry id plus two bitmaps: `present` says whether the entry is in
//! the official map (a reset stat is 0 but still there; the save file and the
//! `markAllDirty` on join both look at it), `dirty` says whether the next `sendStats`
//! has to send it.

use mc_bamboo_data::registries::{custom_stat, entity_type, stat_type};

pub(crate) mod block_awards;
pub(crate) mod cauldron_awards;
pub(crate) mod container_awards;
pub(crate) mod damage;
mod file;
pub(crate) mod movement;
pub(crate) mod use_on_awards;

/// 命令、进度和掉落里的玩家谓词均读当前计数，未授予的有效项目读作零。
/// Commands, advancements and drops read the live counter, including zero for valid unearned stats.
pub(crate) fn player_value(
    players: &std::collections::BTreeMap<crate::inbound::PlayerId, crate::player::Player>,
    name: &str,
    kind: &str,
    entry: &str,
) -> Option<i32> {
    let player = players.values().find(|p| p.name == name)?;
    Some(
        player
            .item_use_stats
            .counter
            .get(Stat::by_name(kind, entry)?),
    )
}

/// 官方 `Stats` 里的九种 `StatType`，判别值就是 `stat_type` 注册表 ID。
///
/// The nine `StatType`s of official `Stats`; the discriminant is the `stat_type`
/// registry id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum StatKind {
    Mined = stat_type::MINED as u8,
    Crafted = stat_type::CRAFTED as u8,
    Used = stat_type::USED as u8,
    Broken = stat_type::BROKEN as u8,
    PickedUp = stat_type::PICKED_UP as u8,
    Dropped = stat_type::DROPPED as u8,
    Killed = stat_type::KILLED as u8,
    KilledBy = stat_type::KILLED_BY as u8,
    Custom = stat_type::CUSTOM as u8,
}

const KINDS: usize = stat_type::TOTAL as usize;

impl StatKind {
    pub(crate) const ALL: [Self; KINDS] = [
        Self::Mined,
        Self::Crafted,
        Self::Used,
        Self::Broken,
        Self::PickedUp,
        Self::Dropped,
        Self::Killed,
        Self::KilledBy,
        Self::Custom,
    ];

    /// 这种统计的条目所在注册表有多少项（官方 `StatType.getRegistry()`）。
    ///
    /// How many entries the registry behind this stat type has (official
    /// `StatType.getRegistry()`).
    fn registry_len(self) -> usize {
        match self {
            Self::Mined => mc_bamboo_data::blocks::BLOCKS.len(),
            Self::Crafted | Self::Used | Self::Broken | Self::PickedUp | Self::Dropped => {
                mc_bamboo_data::items::ITEMS.len()
            }
            Self::Killed | Self::KilledBy => entity_type::TOTAL as usize,
            Self::Custom => custom_stat::TOTAL as usize,
        }
    }

    /// 条目的注册名（带命名空间），ID 越界时是 `None`。
    ///
    /// The registered name of an entry, with its namespace; `None` for an id out of
    /// range.
    pub(crate) fn entry_name(self, id: i32) -> Option<&'static str> {
        let index = usize::try_from(id).ok()?;
        match self {
            Self::Mined => mc_bamboo_data::blocks::BLOCKS
                .get(index)
                .map(|block| block.name),
            Self::Crafted | Self::Used | Self::Broken | Self::PickedUp | Self::Dropped => {
                mc_bamboo_data::items::ITEMS
                    .get(index)
                    .map(|item| item.name)
            }
            Self::Killed | Self::KilledBy => entity_type::NAMES.get(index).copied(),
            Self::Custom => custom_stat::NAMES.get(index).copied(),
        }
    }

    /// 注册名对应的条目 ID。
    ///
    /// The entry id of a registered name.
    fn entry_by_name(self, name: &str) -> Option<i32> {
        match self {
            Self::Mined => mc_bamboo_data::block_by_name(name)
                .and_then(|block| mc_bamboo_data::block_id_of_state(block.first_state)),
            Self::Crafted | Self::Used | Self::Broken | Self::PickedUp | Self::Dropped => {
                mc_bamboo_data::items::ITEMS
                    .iter()
                    .position(|item| item.name == name)
            }
            Self::Killed | Self::KilledBy => {
                entity_type::NAMES.iter().position(|entry| *entry == name)
            }
            Self::Custom => custom_stat::NAMES.iter().position(|entry| *entry == name),
        }
        .and_then(|id| i32::try_from(id).ok())
    }

    /// `stat_type` 注册表里的名字（`minecraft:mined` 等）。
    ///
    /// The name in the `stat_type` registry (`minecraft:mined` and so on).
    pub(crate) fn name(self) -> &'static str {
        stat_type::NAMES[self as usize]
    }

    fn by_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// 官方 `Stat<T>`：统计类型加条目的注册表 ID。
///
/// Official `Stat<T>`: a stat type plus the registry id of its entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Stat {
    pub(crate) kind: StatKind,
    pub(crate) id: i32,
}

impl Stat {
    pub(crate) const fn new(kind: StatKind, id: i32) -> Self {
        Self { kind, id }
    }

    /// 按统计类型选择条目注册表。
    /// Resolve the entry in the registry selected by the stat type.
    pub(crate) fn by_name(kind: &str, entry: &str) -> Option<Self> {
        let kind = StatKind::by_name(kind)?;
        Some(Self::new(kind, kind.entry_by_name(entry)?))
    }

    /// `Stats.CUSTOM.get(id)`。
    pub(crate) const fn custom(id: i32) -> Self {
        Self::new(StatKind::Custom, id)
    }

    /// 官方 `Stat.buildName`：统计类型和条目的名字里 `:` 换成 `.`，中间用 `:` 连起来，
    /// 这就是计分板准则名。
    ///
    /// Official `Stat.buildName`: `:` becomes `.` inside the stat type and the entry
    /// name and the two are joined with `:`. This is the scoreboard criterion name.
    pub(crate) fn criterion(self) -> Option<String> {
        let entry = self.kind.entry_name(self.id)?;
        Some(format!(
            "{}:{}",
            self.kind.name().replace(':', "."),
            entry.replace(':', ".")
        ))
    }
}

/// 一种统计类型的表。第一次写入时才按注册表大小分配，没碰过的类型不占内存。
///
/// The table of one stat type. It is allocated at registry size on the first write, so
/// untouched types cost nothing.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Table {
    values: Vec<i32>,
    present: Vec<u64>,
    dirty: Vec<u64>,
}

impl Table {
    fn ensure(&mut self, len: usize) {
        if self.values.is_empty() {
            self.values = vec![0; len];
            self.present = vec![0; len.div_ceil(64)];
            self.dirty = vec![0; len.div_ceil(64)];
        }
    }

    fn get(&self, index: usize) -> i32 {
        self.values.get(index).copied().unwrap_or(0)
    }

    fn set(&mut self, index: usize, value: i32) {
        self.values[index] = value;
        let bit = 1u64 << (index % 64);
        self.present[index / 64] |= bit;
        self.dirty[index / 64] |= bit;
    }
}

/// 位图里置位的下标，从小到大。
///
/// The set indices of a bitmap, ascending.
fn set_bits(words: &[u64]) -> impl Iterator<Item = usize> + '_ {
    words.iter().enumerate().flat_map(|(word_index, &word)| {
        let mut rest = word;
        std::iter::from_fn(move || {
            (rest != 0).then(|| {
                let bit = rest.trailing_zeros() as usize;
                rest &= rest - 1;
                word_index * 64 + bit
            })
        })
    })
}

/// 官方 `ServerStatsCounter` 的数据部分：值、在不在映射里、要不要发给客户端。
///
/// The data of official `ServerStatsCounter`: values, map membership and what still has
/// to be sent to the client.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct StatsCounter {
    tables: [Table; KINDS],
}

impl StatsCounter {
    fn slot(stat: Stat) -> Option<usize> {
        let index = usize::try_from(stat.id).ok()?;
        (index < stat.kind.registry_len()).then_some(index)
    }

    /// 官方 `StatsCounter.getValue`：没记过的统计是 0。
    ///
    /// Official `StatsCounter.getValue`: a stat never recorded is 0.
    pub(crate) fn get(&self, stat: Stat) -> i32 {
        usize::try_from(stat.id).map_or(0, |index| self.tables[stat.kind as usize].get(index))
    }

    /// 官方 `ServerStatsCounter.setValue`：写值并标脏。
    ///
    /// Official `ServerStatsCounter.setValue`: store the value and mark it dirty.
    pub(crate) fn set(&mut self, stat: Stat, value: i32) {
        let Some(index) = Self::slot(stat) else {
            return;
        };
        let table = &mut self.tables[stat.kind as usize];
        table.ensure(stat.kind.registry_len());
        table.set(index, value);
    }

    /// 官方 `StatsCounter.increment`：`(int) Math.min((long) value + count, 2147483647L)`，
    /// 只有上限，没有下限。
    ///
    /// Official `StatsCounter.increment`: `(int) Math.min((long) value + count,
    /// 2147483647L)`, capped above only.
    pub(crate) fn increment(&mut self, stat: Stat, count: i32) {
        let sum = (i64::from(self.get(stat)) + i64::from(count)).min(i64::from(i32::MAX));
        self.set(stat, sum as i32);
    }

    /// 官方 `ServerStatsCounter.markAllDirty`：映射里的每一项都标脏，进服时调用。
    ///
    /// Official `ServerStatsCounter.markAllDirty`: every entry in the map becomes dirty;
    /// called on join.
    pub(crate) fn mark_all_dirty(&mut self) {
        for table in &mut self.tables {
            table.dirty.clone_from(&table.present);
        }
    }

    /// 一种统计类型里的脏项 `(条目 ID, 累计值)`，ID 升序，并清掉它们的脏标记。
    ///
    /// The dirty entries of one stat type as `(entry id, cumulative value)` in id order;
    /// their dirty flags are cleared.
    pub(crate) fn take_dirty_of(&mut self, kind: StatKind) -> Vec<(i32, i32)> {
        let table = &mut self.tables[kind as usize];
        let dirty: Vec<(i32, i32)> = set_bits(&table.dirty)
            .map(|index| (index as i32, table.values[index]))
            .collect();
        table.dirty.fill(0);
        dirty
    }

    /// 官方 `ServerStatsCounter.sendStats` 要发的内容：`getDirty()` 取走全部脏项，
    /// 每项是 `(统计类型 ID, 条目 ID, 累计值)`。官方的集合是哈希序，这里按类型再按条目排。
    ///
    /// What official `ServerStatsCounter.sendStats` sends: `getDirty()` takes every dirty
    /// entry as `(stat type id, entry id, cumulative value)`. Official iterates a hash
    /// set; this is ordered by type, then entry.
    pub(crate) fn take_dirty(&mut self) -> Vec<(i32, i32, i32)> {
        StatKind::ALL
            .into_iter()
            .flat_map(|kind| {
                self.take_dirty_of(kind)
                    .into_iter()
                    .map(move |(id, value)| (kind as i32, id, value))
            })
            .collect()
    }

    /// 映射里的全部条目，按类型再按条目 ID。
    ///
    /// Every entry in the map, by type and then by entry id.
    pub(crate) fn entries(&self) -> impl Iterator<Item = (Stat, i32)> + '_ {
        StatKind::ALL.into_iter().flat_map(move |kind| {
            let table = &self.tables[kind as usize];
            set_bits(&table.present)
                .map(move |index| (Stat::new(kind, index as i32), table.values[index]))
        })
    }
}

/// 进服时的统计：官方 `PlayerList.getPlayerStats` 从 `players/stats/<uuid>.json` 读，
/// `placeNewPlayer` 接着 `markAllDirty`，这样第一次 `REQUEST_STATS` 会收到全部条目。
///
/// The statistics on join: official `PlayerList.getPlayerStats` reads
/// `players/stats/<uuid>.json` and `placeNewPlayer` then calls `markAllDirty`, so the
/// first `REQUEST_STATS` gets every entry.
pub(crate) fn join_state(text: Option<&str>) -> StatsCounter {
    let mut counter = text.map(StatsCounter::parse).unwrap_or_default();
    counter.mark_all_dirty();
    counter
}

/// 官方 `ServerPlayer.doTick` 每刻加的五项时间统计，顺序照原样：`PLAY_TIME`、
/// `TOTAL_WORLD_TIME`、活着时的 `TIME_SINCE_DEATH`、按着潜行键时的 `CROUCH_TIME`
/// （注册名 `sneak_time`）、没在睡觉时的 `TIME_SINCE_REST`（幻翼刷怪器读它）。
///
/// The five time stats official `ServerPlayer.doTick` awards every tick, in its order:
/// `PLAY_TIME`, `TOTAL_WORLD_TIME`, `TIME_SINCE_DEATH` while alive, `CROUCH_TIME`
/// (registered as `sneak_time`) while the sneak key is down, `TIME_SINCE_REST` while not
/// sleeping (the phantom spawner reads it).
pub(crate) fn tick_timers(region: &mut crate::region::Region) {
    for player in region.players.values_mut() {
        let timers = [
            (custom_stat::PLAY_TIME, true),
            (custom_stat::TOTAL_WORLD_TIME, true),
            (custom_stat::TIME_SINCE_DEATH, player.health.health > 0.0),
            (custom_stat::SNEAK_TIME, player.sync.shift_key_down),
            (custom_stat::TIME_SINCE_REST, player.sleep.is_none()),
        ];
        for (stat, applies) in timers {
            if applies {
                player.item_use_stats.award_custom(stat, 1);
            }
        }
    }
}

/// 官方 `PlayerList.remove` 开头的 `player.awardStat(Stats.LEAVE_GAME)`，在存盘之前。
/// 玩家马上要从岛上拿走，这一刻攒下的计分板变化当场交给主控。
///
/// The `player.awardStat(Stats.LEAVE_GAME)` at the top of official `PlayerList.remove`,
/// before the save. The player is about to leave the island, so the scoreboard changes
/// recorded this tick go to the master right away.
pub(crate) fn on_leave(
    port: &mut crate::global_port::GlobalPort<'_>,
    region: &mut crate::region::Region,
    id: crate::inbound::PlayerId,
) {
    let tracked = region.global.scoreboard.tracks_awards();
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    player
        .item_use_stats
        .award_custom(custom_stat::LEAVE_GAME, 1);
    let changes = player.item_use_stats.take_scores();
    if tracked {
        let name = player.name.clone();
        port.submit(
            region,
            crate::global_port::GlobalEffect::ScoreAwards { name, changes },
        );
    }
}

#[cfg(test)]
mod world_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const JUMP: Stat = Stat::custom(custom_stat::JUMP);

    #[test]
    fn an_unrecorded_stat_reads_zero_and_is_not_an_entry() {
        let counter = StatsCounter::default();
        assert_eq!(counter.get(JUMP), 0);
        assert_eq!(counter.entries().count(), 0);
    }

    #[test]
    fn increment_adds_and_caps_at_the_int_maximum() {
        let mut counter = StatsCounter::default();
        counter.increment(JUMP, 3);
        counter.increment(JUMP, 4);
        assert_eq!(counter.get(JUMP), 7);
        counter.increment(JUMP, i32::MAX);
        assert_eq!(counter.get(JUMP), i32::MAX);
    }

    /// 官方 `awardStat(stat, 0)` 也走 `setValue`：值是 0，但进了映射并且是脏的。
    ///
    /// Official `awardStat(stat, 0)` still runs `setValue`: the value is 0 yet the entry
    /// is in the map and dirty.
    #[test]
    fn a_zero_award_still_creates_a_dirty_entry() {
        let mut counter = StatsCounter::default();
        counter.increment(JUMP, 0);
        assert_eq!(counter.entries().collect::<Vec<_>>(), vec![(JUMP, 0)]);
        assert_eq!(
            counter.take_dirty(),
            vec![(stat_type::CUSTOM, custom_stat::JUMP, 0)]
        );
    }

    #[test]
    fn dirty_entries_are_taken_once_in_type_then_id_order() {
        let mut counter = StatsCounter::default();
        counter.increment(JUMP, 1);
        counter.increment(Stat::new(StatKind::Used, 70), 2);
        counter.increment(Stat::new(StatKind::Mined, 1), 5);
        counter.increment(Stat::new(StatKind::Used, 3), 1);
        assert_eq!(
            counter.take_dirty(),
            vec![
                (stat_type::MINED, 1, 5),
                (stat_type::USED, 3, 1),
                (stat_type::USED, 70, 2),
                (stat_type::CUSTOM, custom_stat::JUMP, 1),
            ]
        );
        assert!(counter.take_dirty().is_empty());
    }

    #[test]
    fn mark_all_dirty_resends_every_entry_including_reset_ones() {
        let mut counter = StatsCounter::default();
        counter.increment(JUMP, 2);
        counter.set(Stat::custom(custom_stat::TIME_SINCE_REST), 0);
        counter.take_dirty();
        counter.mark_all_dirty();
        assert_eq!(
            counter.take_dirty(),
            vec![
                (stat_type::CUSTOM, custom_stat::TIME_SINCE_REST, 0),
                (stat_type::CUSTOM, custom_stat::JUMP, 2),
            ]
        );
    }

    #[test]
    fn ids_outside_the_registry_are_ignored() {
        let mut counter = StatsCounter::default();
        counter.increment(Stat::custom(-1), 1);
        counter.increment(Stat::custom(custom_stat::TOTAL as i32), 1);
        assert_eq!(counter.entries().count(), 0);
        assert_eq!(counter.get(Stat::custom(-1)), 0);
    }

    #[test]
    fn criterion_names_follow_stat_build_name() {
        assert_eq!(
            JUMP.criterion().as_deref(),
            Some("minecraft.custom:minecraft.jump")
        );
        assert_eq!(
            Stat::new(StatKind::Mined, 1).criterion().as_deref(),
            Some("minecraft.mined:minecraft.stone")
        );
        assert_eq!(Stat::custom(-1).criterion(), None);
    }
}
