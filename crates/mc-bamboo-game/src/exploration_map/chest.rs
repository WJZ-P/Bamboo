//! 有藏宝图的容器等后台定位完毕，再按原顺序用战利品随机源填槽。
//! Containers with treasure maps wait for a lookup before filling slots in loot RNG order.

use std::{
    borrow::Cow,
    collections::{BTreeMap, VecDeque},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
};

use mc_bamboo_core::{BlockPos, ChunkPos, DimId};
use mc_bamboo_loot::ExplorationMapRequest;
use mc_bamboo_nbt::Tag;
use mc_bamboo_storage::chunk_io::{StructureReader, StructuresOnDisk};

use crate::{
    biome_lookup::LevelBiomes,
    container_loot::{self, ContainerLoot},
    inbound::PlayerId,
    map::MapItemSavedData,
    region::Region,
    world::World,
    world_options::WorldGenConfig,
};

pub(crate) const TREASURE_DESTINATION: &str = "#minecraft:on_treasure_maps";

/// 三张内置藏宝图表都用相同的搜索参数。
/// The three built-in treasure map tables share their search parameters.
pub(crate) fn treasure_table(table: &str) -> bool {
    matches!(
        table.strip_prefix("minecraft:").unwrap_or(table),
        "chests/shipwreck_map" | "chests/underwater_ruin_big" | "chests/underwater_ruin_small"
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OpenChest {
    player: PlayerId,
    pos: BlockPos,
    dim: DimId,
    menu_counter: i32,
    tables: Vec<(BlockPos, ContainerLoot)>,
}

pub(crate) fn defer(
    region: &mut Region,
    player: PlayerId,
    pos: BlockPos,
    cells: impl IntoIterator<Item = BlockPos>,
) -> bool {
    if !region.global.world_gen.generate_structures {
        return false;
    }
    let Some(opener) = region.players.get(&player) else {
        return false;
    };
    let tables: Vec<_> = cells
        .into_iter()
        .filter_map(|cell| {
            let loot = container_loot::pending(region.containers.get(&cell)?)?;
            treasure_table(&loot.table).then_some((cell, loot))
        })
        .collect();
    if tables.is_empty() {
        return false;
    }
    let request = OpenChest {
        player,
        pos,
        dim: region.dim,
        menu_counter: opener.container_counter,
        tables,
    };
    if !region.block_changes.exploration_chests.contains(&request) {
        region.block_changes.exploration_chests.push(request);
    }
    true
}

pub(crate) struct PreparedMap {
    pub(crate) target: BlockPos,
    pub(crate) data: MapItemSavedData,
}

pub(crate) type ChestMaps = BTreeMap<BlockPos, Option<PreparedMap>>;

struct Job {
    config: WorldGenConfig,
    loaded: BTreeMap<ChunkPos, Option<Tag>>,
    reader: Option<StructureReader>,
    cells: Vec<BlockPos>,
    done: Sender<ChestMaps>,
}

impl Job {
    fn run(self) {
        let Some(destination) =
            mc_bamboo_data::expand_structure_map_destination(TREASURE_DESTINATION)
        else {
            let _ = self.done.send(ChestMaps::new());
            return;
        };
        let facts = mc_bamboo_data::dimension::DimensionFacts::of(self.config.dimension);
        let chunks = mc_bamboo_world::store::ChunkStore::loaded_for(facts);
        let biomes = LevelBiomes::new(&chunks, &self.config);
        let result = self
            .cells
            .into_iter()
            .map(|origin| {
                let request = ExplorationMapRequest {
                    origin: (origin.x, origin.y, origin.z),
                    destination: TREASURE_DESTINATION,
                    decoration: "minecraft:red_x",
                    zoom: 1,
                    search_radius: 50,
                    skip_existing_chunks: false,
                };
                let prepared = crate::worldgen_structures::locate_structure_with(
                    &self.config,
                    &destination,
                    origin,
                    request.search_radius,
                    |pos| {
                        if let Some(tag) = self.loaded.get(&pos) {
                            return Ok(Some(tag.as_ref().map(Cow::Borrowed)));
                        }
                        let Some(reader) = &self.reader else {
                            return Ok(None);
                        };
                        match reader.read(pos)? {
                            StructuresOnDisk::Missing => Ok(None),
                            StructuresOnDisk::Chunk(tag) => Ok(Some(tag.map(Cow::Owned))),
                        }
                    },
                )
                .map(|(target, _)| PreparedMap {
                    target,
                    data: super::prepare_exploration_map(
                        facts.key,
                        self.config.sea_level(),
                        |x, y, z| Some(biomes.biome(BlockPos::new(x, y, z)) as i32),
                        &request,
                        target,
                    ),
                });
                (origin, prepared)
            })
            .collect();
        let _ = self.done.send(result);
    }
}

#[derive(Default)]
pub(crate) struct ChestSearches {
    queue: VecDeque<OpenChest>,
    active: Option<(OpenChest, Receiver<ChestMaps>)>,
    ready: Option<(OpenChest, ChestMaps)>,
    worker: Option<Sender<Job>>,
}

impl ChestSearches {
    fn push(&mut self, request: OpenChest) {
        if self
            .active
            .as_ref()
            .is_some_and(|(active, _)| active == &request)
            || self
                .ready
                .as_ref()
                .is_some_and(|(ready, _)| ready == &request)
            || self.queue.contains(&request)
        {
            return;
        }
        self.queue.retain(|other| other.player != request.player);
        self.queue.push_back(request);
    }

    fn submit(&mut self, job: Job) -> bool {
        if self.worker.is_none() {
            let (send, receive) = mpsc::channel::<Job>();
            match std::thread::Builder::new()
                .name("exploration-maps".into())
                .spawn(move || {
                    while let Ok(job) = receive.recv() {
                        job.run();
                    }
                }) {
                Ok(_) => self.worker = Some(send),
                Err(error) => tracing::warn!(%error, "could not start exploration map worker"),
            }
        }
        let sent = self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.send(job).is_ok());
        if !sent {
            self.worker = None;
        }
        sent
    }
}

fn matches_open(region: &Region, request: &OpenChest) -> bool {
    region.dim == request.dim
        && region.players.get(&request.player).is_some_and(|player| {
            player.container_counter == request.menu_counter
                && crate::interaction::within_reach(player, request.pos)
        })
        && region.links.is_open(request.player)
        && request.tables.iter().all(|(pos, loot)| {
            region.chunks.is_loaded(pos.chunk())
                && region.containers.get(pos).is_some_and(|entry| {
                    container_loot::pending(entry).is_none_or(|pending| &pending == loot)
                })
        })
}

impl World {
    /// 主控收取后台结果，重新验证箱子，再在求值时分配地图 ID。
    /// Revalidate the chest when the result arrives and allocate map IDs during loot evaluation.
    pub(crate) fn poll_exploration_chests(&mut self) {
        let searches = &mut self.master.exploration_chests;
        for request in std::mem::take(&mut self.master.global.exploration_chests) {
            searches.push(request);
        }
        if let Some((_, receiver)) = &searches.active {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Disconnected) => {
                    tracing::warn!("exploration map worker stopped before returning a result");
                    Some(ChestMaps::new())
                }
                Err(TryRecvError::Empty) => None,
            };
            if let Some(result) = result
                && let Some((request, _)) = searches.active.take()
            {
                searches.ready = Some((request, result));
            }
        }
        let mut published = false;
        if let Some((request, mut maps)) = searches.ready.take()
            && let Some(island_id) = self.islands.island_of_player(request.player)
        {
            if let Some(island) = self.islands.get_mut(island_id) {
                if matches_open(&island.region, &request) {
                    crate::menu::open_block_with_exploration_maps(
                        &mut island.region,
                        request.player,
                        request.pos,
                        &mut maps,
                        self.master.global.maps_mut(),
                    );
                    published = true;
                }
            } else {
                searches.ready = Some((request, maps));
            }
        }
        if searches.active.is_none()
            && searches.ready.is_none()
            && let Some(request) = searches.queue.front()
            && !self
                .islands
                .away_ids()
                .iter()
                .any(|id| crate::island::dim_of(*id) == request.dim)
        {
            let request = searches.queue.pop_front().expect("已检查队首");
            if self
                .islands
                .island_of_player(request.player)
                .and_then(|id| self.islands.get(id))
                .is_some_and(|island| matches_open(&island.region, &request))
            {
                let config = self.master.global.world_gen.for_dimension(request.dim);
                let loaded = self
                    .islands
                    .parked()
                    .filter(|island| island.region.dim == request.dim)
                    .flat_map(|island| {
                        let chunks = &island.region.chunks;
                        chunks
                            .loaded_unordered()
                            .map(move |pos| (pos, chunks.chunk(pos).archive().structures.clone()))
                    })
                    .collect();
                let reader = self
                    .master
                    .host
                    .get(request.dim)
                    .and_then(|host| host.io())
                    .map(|io| io.structure_reader());
                let cells = request.tables.iter().map(|(pos, _)| *pos).collect();
                let (done, receiver) = mpsc::channel();
                if searches.submit(Job {
                    config,
                    loaded,
                    reader,
                    cells,
                    done,
                }) {
                    searches.active = Some((request, receiver));
                } else {
                    searches.ready = Some((request, ChestMaps::new()));
                }
            }
        }
        if published {
            self.publish_global();
        }
    }
}
