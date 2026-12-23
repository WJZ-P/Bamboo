//! 实况的出口：谁在线、各人在哪、各个岛忙不忙。取样在世界线程那一头（[`mc_bamboo_game::live`]），
//! 这里只管叫醒等着的一方。
//!
//! Where live data comes out: who is online, where they are and how busy each island is. The world
//! thread's side takes the samples ([`mc_bamboo_game::live`]); this only wakes whoever waits.

use std::{collections::HashMap, sync::Arc};

use base64::{Engine, engine::general_purpose::STANDARD};
use mc_bamboo_game::live::LiveFeed;
pub use mc_bamboo_game::live::{
    ChunkPos, DimId, Frame, IslandRow, IslandState, IslandSurvey, Latest, LiveIslands, LivePlayers,
    Online, PlayerRow, Vec3,
};
use tokio::sync::{Notify, oneshot};

/// 一次运行的实况，克隆出来的是同一份。等变化的（[`Self::changed`]）同时只能有一个。
///
/// The live data of one run; clones share it. Only one task at a time may wait for changes with
/// [`Self::changed`].
#[derive(Clone)]
pub struct Live {
    feed: Arc<LiveFeed>,
    changed: Arc<Notify>,
}

/// 岛没能数成。 / Why an island could not be counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurveyError {
    /// 岛没了：人走光了，或者和别的岛合到了一起。 / The island is gone: left by all, or merged.
    Gone,
    /// 世界停了。 / The world has stopped.
    Stopped,
}

impl Default for Live {
    fn default() -> Self {
        let changed = Arc::<Notify>::default();
        let bell = Arc::clone(&changed);
        Self {
            feed: Arc::new(LiveFeed::new(move || bell.notify_one())),
            changed,
        }
    }
}

impl Live {
    pub(crate) fn feed(&self) -> Arc<LiveFeed> {
        Arc::clone(&self.feed)
    }

    /// 从现在起跟着在线名单。 / From now on, follow the list of who is online.
    pub fn follow_roster(&self) {
        self.feed.follow_roster();
    }

    /// 现在有人在看哪几样，有的话约每秒一帧。都没人看时世界线程每刻只多一次原子读。
    ///
    /// What is being watched now, for about a frame per second. With nothing watched the world
    /// thread reads one more atomic per tick and that is all.
    pub fn watch(&self, players: bool, islands: bool) {
        self.feed.watch(players, islands);
    }

    pub fn latest(&self) -> Latest {
        self.feed.latest()
    }

    /// 等名单或者帧换一份。在等之前换的也算，不会漏。
    /// Wait for a new list or frame. One that came before the wait began counts too.
    pub async fn changed(&self) {
        self.changed.notified().await;
    }

    /// 请一个岛在自己的下一刻里数一数上面有什么，不等别的岛。岛卡住时会一直等，调用方自己加
    /// 时限。
    ///
    /// Have an island count what it holds during its own next tick, whatever the others do. A stuck
    /// island never answers, so callers add a time limit.
    pub async fn survey(&self, island: u32) -> Result<IslandSurvey, SurveyError> {
        let (send, answer) = oneshot::channel();
        self.feed.survey(island, move |found| {
            let _ = send.send(found);
        });
        match answer.await {
            Ok(found) => found.ok_or(SurveyError::Gone),
            Err(_) => Err(SurveyError::Stopped),
        }
    }
}

/// 三个维度的名字，下标和 [`PlayerRow::dim`]、[`IslandRow::dim`] 的一致。
/// The names of the three dimensions, indexed like [`PlayerRow::dim`] and [`IslandRow::dim`].
pub const DIMENSIONS: [&str; DimId::COUNT] = [
    DimId::Overworld.key(),
    DimId::Nether.key(),
    DimId::End.key(),
];

/// 岛的形状，发给界面的样子。一格是 64×64 个方块，也就是 4×4 个区块。
/// An island's shape as sent to the UI. A cell is 64 by 64 blocks, or 4 by 4 chunks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cells {
    /// base64，每格 6 字节小端：i16 x、i16 z（方块坐标除以 64，再减去 `origin`）、u16 这一格里
    /// 哪些区块在加载（位 = z*4 + x）。按坐标排好，同样的形状写出来总是一样。
    ///
    /// Base64, six little-endian bytes a cell: i16 x and i16 z (block position / 64, less
    /// `origin`) and a u16 of the loaded chunks in it (bit = z*4 + x). Sorted, so one shape always
    /// reads the same.
    pub data: String,
    /// 离原点两百万格以外，i16 装不下格子坐标时才有。
    /// Only for islands beyond two million blocks, whose cells do not fit into an i16.
    pub origin: Option<[i32; 2]>,
}

impl Cells {
    pub fn of(chunks: &[ChunkPos]) -> Self {
        let mut loaded = HashMap::<[i32; 2], u16>::new();
        for chunk in chunks {
            let bit = (chunk.z & 3) * 4 + (chunk.x & 3);
            *loaded.entry([chunk.x >> 2, chunk.z >> 2]).or_default() |= 1 << bit;
        }
        let mut cells: Vec<([i32; 2], u16)> = loaded.into_iter().collect();
        cells.sort_unstable();
        let fits = |[x, z]: [i32; 2]| Some([i16::try_from(x).ok()?, i16::try_from(z).ok()?]);
        let origin = if cells.iter().all(|&(cell, _)| fits(cell).is_some()) {
            None
        } else {
            let middle = |axis: usize| {
                let along = || cells.iter().map(|(cell, _)| cell[axis]);
                let (least, most) = (along().min()?, along().max()?);
                let span = most - least;
                (span <= 2 * i32::from(i16::MAX)).then_some(least + span / 2)
            };
            middle(0).zip(middle(1)).map(|(x, z)| [x, z])
        };
        let [east, south] = origin.unwrap_or_default();
        let mut bytes = Vec::with_capacity(cells.len() * 6);
        for ([x, z], bits) in cells {
            // 全服只有一个岛、人又隔着四百万格时才会放不下，那时只画离原点近的。
            // Only cells near the origin are kept when a single island holds players four million
            // blocks apart.
            if let Some([x, z]) = fits([x - east, z - south]) {
                bytes.extend(x.to_le_bytes());
                bytes.extend(z.to_le_bytes());
                bytes.extend(bits.to_le_bytes());
            }
        }
        Self {
            data: STANDARD.encode(bytes),
            origin,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(cells: &Cells) -> Vec<(i16, i16, u16)> {
        let bytes = STANDARD.decode(&cells.data).unwrap();
        let pair = |bytes: &[u8]| [bytes[0], bytes[1]];
        bytes
            .chunks(6)
            .map(|cell| {
                (
                    i16::from_le_bytes(pair(cell)),
                    i16::from_le_bytes(pair(&cell[2..])),
                    u16::from_le_bytes(pair(&cell[4..])),
                )
            })
            .collect()
    }

    #[test]
    fn chunks_fold_into_cells_of_sixteen() {
        assert_eq!(
            DIMENSIONS,
            [
                "minecraft:overworld",
                "minecraft:the_nether",
                "minecraft:the_end"
            ]
        );
        let chunks = [
            ChunkPos::new(5, 2),
            ChunkPos::new(0, 0),
            ChunkPos::new(3, 3),
            ChunkPos::new(-1, -4),
        ];
        let cells = Cells::of(&chunks);
        assert_eq!(cells.origin, None);
        assert_eq!(
            decoded(&cells),
            [(-1, -1, 1 << 3), (0, 0, 1 | 1 << 15), (1, 0, 1 << 9)]
        );
        let mut turned = chunks;
        turned.reverse();
        assert_eq!(Cells::of(&turned), cells, "先后不影响");
        assert_eq!(Cells::of(&[]).data, "");
    }

    #[test]
    fn far_away_cells_are_told_from_an_origin() {
        // 世界边界附近：三千万格。 / Near the world border, thirty million blocks out.
        let far = 30_000_000 >> 4;
        let chunks = [ChunkPos::new(far, -far), ChunkPos::new(far + 8, -far)];
        let cells = Cells::of(&chunks);
        let [x, z] = cells.origin.expect("i16 装不下");
        let there: Vec<[i32; 2]> = decoded(&cells)
            .iter()
            .map(|&(cx, cz, _)| [i32::from(cx) + x, i32::from(cz) + z])
            .collect();
        assert_eq!(there, [[far >> 2, -far >> 2], [(far + 8) >> 2, -far >> 2]]);
        // 刚好跨过那条线的岛整个都在。 / An island across that line is whole.
        let line = 1 << 17;
        let chunks: Vec<ChunkPos> = (-8..8).map(|x| ChunkPos::new(line + x, 0)).collect();
        assert_eq!(decoded(&Cells::of(&chunks)).len(), 4);
        // 一个岛横跨整个世界：画得下的是离原点近的那些。
        // One island across the whole world: those near the origin are shown.
        let chunks = [ChunkPos::new(0, 0), ChunkPos::new(far, 0)];
        let cells = Cells::of(&chunks);
        assert_eq!((cells.origin, decoded(&cells)), (None, vec![(0, 0, 1)]));
    }

    #[tokio::test]
    async fn a_change_before_the_wait_is_not_missed() {
        let live = Live::default();
        (live.changed).notify_one();
        tokio::time::timeout(std::time::Duration::from_secs(5), live.changed())
            .await
            .expect("先换了再等也算");
    }
}
