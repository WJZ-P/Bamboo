//! 海豚引路去宝藏的结构定位：`DolphinSwimToTreasureGoal.start` 里官方同步调用的
//! `findNearestMapStructure(#dolphin_located, blockPosition(), 50, false)`。
//!
//! 这次搜索可能要扫几千个区块的结构起点，所以不在岛线程上做：效果阶段拍下这座岛已加载区块
//! 里存的结构，连同生成器配置交给一条常驻的后台线程，算完填进海豚自己的结果格
//! （[`TreasureSlot`]）。结果格跟着海豚走，换岛、合岛都不丢。没有海豚在找时这条线程
//! 不会起来，岛上也不多做任何事。搜索和 `/locate structure` 是同一套
//! （`locate_structure_with`）：没加载的区块按放置规则从生成器算结构起点。
//!
//! The structure lookup for a dolphin leading to treasure: the
//! `findNearestMapStructure(#dolphin_located, blockPosition(), 50, false)` that vanilla calls
//! synchronously in `DolphinSwimToTreasureGoal.start`. The search may scan the structure
//! starts of thousands of chunks, so it stays off the island thread: the effect phase
//! snapshots the structures stored in the island's loaded chunks and hands them, with the
//! generator config, to a resident background thread, which fills the dolphin's own result
//! cell ([`TreasureSlot`]). The cell travels with the dolphin, so moving between or merging
//! islands loses nothing. With no dolphin searching, the thread never starts and islands do
//! no extra work. The search is the `/locate structure` one (`locate_structure_with`):
//! unloaded chunks get their structure starts from the generator by placement rules.

use std::sync::{
    Mutex,
    mpsc::{self, Sender},
};

use mc_bamboo_blocks::entity::{EntityUid, mob::dolphin::TreasureSlot};
use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_nbt::Tag;

use crate::{region::Region, world_options::WorldGenConfig};

/// `DolphinSwimToTreasureGoal.start` 传给 `findNearestMapStructure` 的搜索半径（放置网格圈数）。
///
/// The search radius (in placement cells) `DolphinSwimToTreasureGoal.start` passes to
/// `findNearestMapStructure`.
const RADIUS: i32 = 50;

/// 官方的结构标签。
///
/// The vanilla structure tag.
const TAG: &str = "#minecraft:dolphin_located";

/// 结果格的守卫：任务被丢掉（线程没了、发不出去）还没填时填「没找到」，海豚不会一直等。
///
/// A guard on the result cell: a job dropped unfilled (thread gone, send failed) fills
/// "not found", so the dolphin never waits forever.
struct Fill(TreasureSlot);

impl Fill {
    fn set(self, found: Option<BlockPos>) {
        let _ = self.0.0.set(found);
    }
}

impl Drop for Fill {
    fn drop(&mut self) {
        let _ = self.0.0.set(None);
    }
}

/// 一次定位：起点、生成器配置、提交时已加载区块存下的结构（`None` 是加载了但没有结构），
/// 和要填的结果格。
///
/// One lookup: the origin, the generator config, the structures stored in the chunks loaded
/// at submission (`None` is loaded with no structures), and the cell to fill.
struct Job {
    config: WorldGenConfig,
    origin: BlockPos,
    loaded: Vec<(ChunkPos, Option<Box<Tag>>)>,
    destination: Vec<String>,
    fill: Fill,
}

impl Job {
    fn run(mut self) {
        self.loaded.sort_unstable_by_key(|(pos, _)| *pos);
        let found = crate::worldgen_structures::locate_structure(
            &self.config,
            &self.destination,
            self.origin,
            RADIUS,
            |pos| {
                self.loaded
                    .binary_search_by_key(&pos, |(chunk, _)| *chunk)
                    .ok()
                    .map(|index| self.loaded[index].1.as_deref())
            },
        )
        .map(|(pos, _)| pos);
        self.fill.set(found);
    }
}

/// 常驻的后台线程。第一次有海豚找宝藏时才起。
///
/// The resident background thread, started by the first dolphin that looks for treasure.
static WORKER: Mutex<Option<Sender<(mc_bamboo_data::world_data::Carried, Job)>>> = Mutex::new(None);

/// 半径是放置网格圈数，候选起点可能远在 50 个区块之外。所有已加载区块都要记下，
/// 否则没有起点的区块会回退到生成器。只拷贝目标起点，不拷贝引用和无关结构件。
/// The radius counts placement cells. Even distant loaded chunks with no start
/// must suppress generator fallback. Copy only matching starts, never references.
fn snapshot(
    chunks: &mc_bamboo_world::store::ChunkStore,
    destination: &[String],
) -> Vec<(ChunkPos, Option<Box<Tag>>)> {
    chunks
        .loaded_unordered()
        .map(|pos| {
            let tag = chunks
                .chunk(pos)
                .archive()
                .structures
                .as_ref()
                .and_then(|tag| {
                    let Tag::Compound(starts) = mc_bamboo_storage::chunk_nbt::field(tag, "starts")?
                    else {
                        return None;
                    };
                    let wanted = starts
                        .iter()
                        .filter(|(name, _)| {
                            destination.iter().any(|id| {
                                id == name || id.strip_prefix("minecraft:") == Some(name.as_str())
                            })
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    (!wanted.is_empty()).then(|| {
                        Box::new(Tag::Compound(vec![(
                            "starts".to_owned(),
                            Tag::Compound(wanted),
                        )]))
                    })
                });
            (pos, tag)
        })
        .collect()
}

/// 落地 [`mc_bamboo_blocks::Effect::LocateDolphinTreasure`]：海豚还在等时，拍下搜索范围内
/// 已加载区块的结构，交给后台线程。
///
/// Applies [`mc_bamboo_blocks::Effect::LocateDolphinTreasure`]: while the dolphin still
/// waits, snapshot the structures of the loaded chunks in range and hand them to the
/// background thread.
pub(crate) fn request(region: &mut Region, dolphin: EntityUid, origin: BlockPos) {
    let Some(slot) = region
        .entities
        .with_mut(dolphin, |entity| {
            entity
                .kind
                .mob()
                .and_then(|mob| mob.dolphin.pending_slot().cloned())
        })
        .flatten()
    else {
        return;
    };
    let fill = Fill(slot);
    if !region.global.world_gen.generate_structures {
        fill.set(None);
        return;
    }
    let Some(destination) = mc_bamboo_data::expand_structure_map_destination(TAG) else {
        return;
    };
    let loaded = snapshot(&region.chunks, &destination);
    let job = Job {
        config: region.global.world_gen.clone(),
        origin,
        loaded,
        destination,
        fill,
    };
    submit(job);
}

/// 交给后台线程；线程还没起就起一条。起不来或发不出去时任务被丢掉，守卫填「没找到」。
///
/// Hand the job to the background thread, starting it if needed. If it cannot start or the
/// send fails, the job is dropped and the guard fills "not found".
fn submit(job: Job) {
    let Ok(mut worker) = WORKER.lock() else {
        return;
    };
    if worker.is_none() {
        let (send, receive) = mpsc::channel::<(mc_bamboo_data::world_data::Carried, Job)>();
        match std::thread::Builder::new()
            .name("dolphin-treasure".into())
            .spawn(move || {
                while let Ok((world, job)) = receive.recv() {
                    // 每份活绑一次提交方的世界，干完就放。
                    // Bind the submitter's world once per job and let go afterwards.
                    let _bound = world.bind();
                    job.run();
                }
            }) {
            Ok(_) => *worker = Some(send),
            Err(error) => {
                tracing::warn!(%error, "could not start the dolphin treasure worker");
                return;
            }
        }
    }
    if let Some(send) = worker.as_ref()
        && let Err(mpsc::SendError((_, job))) =
            send.send((mc_bamboo_data::world_data::carry(), job))
    {
        *worker = None;
        drop(job);
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use mc_bamboo_blocks::entity::{
        Entity,
        mob::{MobType, dolphin::TreasureSearch},
    };

    use super::*;
    use crate::world_options::LevelType;

    /// 海豚的定位请求在后台算完，结果格里是
    /// `findNearestMapStructure(#dolphin_located, origin, 50, false)` 的答案；不在等的海豚
    /// 不排任务。
    ///
    /// A dolphin's lookup finishes in the background with the answer of
    /// `findNearestMapStructure(#dolphin_located, origin, 50, false)` in its cell; a dolphin
    /// that is not waiting queues nothing.
    #[test]
    fn a_waiting_dolphin_gets_the_nearest_dolphin_located_structure() {
        let config = WorldGenConfig {
            seed: 42,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        let origin = BlockPos::new(0, 50, 0);
        let destination = mc_bamboo_data::expand_structure_map_destination(TAG).expect("tag");
        let expected = crate::worldgen_structures::find_nearest_map_structure(
            &config,
            &destination,
            origin,
            RADIUS,
            false,
        )
        .expect("an ocean ruin or shipwreck within 50 placement cells");
        let mut region = Region::new(10, 20, false);
        region.global.world_gen = config;
        // 真服务端的区块表是「已加载」模式：没加载的区块从生成器取起点。
        // A real server keeps chunks in loaded mode: unloaded chunks read the generator.
        region.chunks = mc_bamboo_world::store::ChunkStore::loaded();
        let slot = TreasureSlot::default();
        let mut spawn = |search| {
            let mut dolphin =
                Entity::by_mob_type(MobType::Dolphin, mc_bamboo_core::Vec3::new(0.5, 50.0, 0.5));
            dolphin.with_mob(|_, mob| mob.dolphin.search = search);
            region.entities.spawn(dolphin)
        };
        let waiting = spawn(TreasureSearch::Pending(slot.clone()));
        let idle = spawn(TreasureSearch::Idle);
        request(&mut region, idle, origin);
        request(&mut region, waiting, origin);
        let started = Instant::now();
        while slot.0.get().is_none() {
            assert!(started.elapsed() < Duration::from_secs(600), "no answer");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(slot.0.get(), Some(&Some(expected)));
    }

    /// 搜索和 `/locate structure` 是同一套（`locate_structure_with`）：目标结构的起点区块
    /// 没加载时从生成器算出来；同一个区块已加载、但存档里没有这个结构时跳过它，换下一个。
    ///
    /// The search is the `/locate structure` one (`locate_structure_with`): an unloaded start
    /// chunk is answered from the generator, while the same chunk loaded without that
    /// structure in its save is skipped for the next one.
    #[test]
    fn unloaded_start_chunks_come_from_the_generator() {
        let config = WorldGenConfig {
            seed: 42,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        let origin = BlockPos::new(0, 50, 0);
        let destination = mc_bamboo_data::expand_structure_map_destination(TAG).expect("tag");
        let nearest = crate::worldgen_structures::find_nearest_map_structure(
            &config,
            &destination,
            origin,
            RADIUS,
            false,
        )
        .expect("an ocean ruin or shipwreck within 50 placement cells");
        let start = ChunkPos::new(nearest.x >> 4, nearest.z >> 4);
        let ask = |loaded: &[ChunkPos]| {
            let mut region = Region::new(10, 20, false);
            region.global.world_gen = config.clone();
            region.chunks = mc_bamboo_world::store::ChunkStore::loaded();
            for &pos in loaded {
                region.chunks.mark_loaded(pos);
            }
            let slot = TreasureSlot::default();
            let mut dolphin =
                Entity::by_mob_type(MobType::Dolphin, mc_bamboo_core::Vec3::new(0.5, 50.0, 0.5));
            dolphin.with_mob(|_, mob| mob.dolphin.search = TreasureSearch::Pending(slot.clone()));
            let uid = region.entities.spawn(dolphin);
            request(&mut region, uid, origin);
            let started = Instant::now();
            while slot.0.get().is_none() {
                assert!(started.elapsed() < Duration::from_secs(600), "no answer");
                std::thread::sleep(Duration::from_millis(20));
            }
            *slot.0.get().expect("answered")
        };
        // 起点区块没加载（只加载了海豚脚下那块）：照生成器找到最近的那个。
        // The start chunk is unloaded (only the dolphin's own chunk is): the nearest is found.
        assert_eq!(ask(&[ChunkPos::new(0, 0)]), Some(nearest));
        // 起点区块已加载、存档里没有结构：跳过，答案换成去掉它以后最近的那个。
        // The start chunk is loaded with no saved structure: it is skipped.
        let without = crate::worldgen_structures::locate_structure_with(
            &config,
            &destination,
            origin,
            RADIUS,
            |pos| Ok((pos == start).then_some(None)),
        )
        .map(|(pos, _)| pos);
        assert_ne!(without, Some(nearest));
        assert_eq!(ask(&[start]), without);
    }

    #[test]
    fn treasure_snapshot_keeps_distant_loaded_cells_and_only_matching_starts() {
        let mut chunks = mc_bamboo_world::store::ChunkStore::loaded();
        let empty = ChunkPos::new(-80, 3);
        let saved = ChunkPos::new(76, -91);
        chunks.mark_loaded(empty);
        chunks.mark_loaded(saved);
        let tag = mc_bamboo_nbt::parse_snbt(
            r#"{starts:{shipwreck:{ChunkX:76},"minecraft:village_plains":{}},References:{}}"#,
        )
        .unwrap();
        assert!(chunks.set_structures(saved, tag));
        let loaded = snapshot(
            &chunks,
            &mc_bamboo_data::expand_structure_map_destination(TAG).unwrap(),
        );
        assert!(loaded.contains(&(empty, None)));
        let wanted = mc_bamboo_nbt::parse_snbt("{starts:{shipwreck:{ChunkX:76}}}").unwrap();
        assert!(loaded.contains(&(saved, Some(Box::new(wanted)))));
    }

    /// 不生成结构时当场填「没找到」，不起线程；守卫在任务被丢掉时也填「没找到」。
    ///
    /// Without structures the cell is filled "not found" at once with no thread; the guard
    /// also fills "not found" when a job is dropped.
    #[test]
    fn no_structures_or_a_dropped_job_answers_not_found() {
        let mut region = Region::new(10, 20, false);
        region.global.world_gen.generate_structures = false;
        let slot = TreasureSlot::default();
        let mut dolphin =
            Entity::by_mob_type(MobType::Dolphin, mc_bamboo_core::Vec3::new(0.5, 50.0, 0.5));
        dolphin.with_mob(|_, mob| mob.dolphin.search = TreasureSearch::Pending(slot.clone()));
        let uid = region.entities.spawn(dolphin);
        request(&mut region, uid, BlockPos::new(0, 50, 0));
        assert_eq!(slot.0.get(), Some(&None));
        let dropped = TreasureSlot::default();
        drop(Fill(dropped.clone()));
        assert_eq!(dropped.0.get(), Some(&None));
    }
}
