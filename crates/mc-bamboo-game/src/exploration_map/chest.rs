//! 有藏宝图的容器等后台定位完毕，再按原顺序用战利品随机源填槽。
//! Containers with treasure maps wait for a lookup before filling slots in loot RNG order.

use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
};

use mc_bamboo_core::{BlockPos, DimId};
use mc_bamboo_loot::{
    ChestParams, ExplorationMapRequest, ExplorationMapResult, LootContainer, LootStack, chest_loot,
};

use crate::{
    block_drops::ChunkLevel,
    container_loot::{self, ContainerLoot},
    inbound::PlayerId,
    region::Region,
    world::World,
};

use super::{PreparedMap, trade::Search};

pub(crate) fn treasure_table(table: &str) -> bool {
    matches!(
        table.strip_prefix("minecraft:").unwrap_or(table),
        "chests/shipwreck_map"
            | "chests/underwater_ruin_big"
            | "chests/underwater_ruin_small"
            | "chests/abandoned_camp_common_chest"
            | "chests/abandoned_camp_secret_chest"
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

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct MapQuery {
    origin: (i32, i32, i32),
    destination: String,
    decoration: String,
    zoom: i8,
    search_radius: i32,
    skip_existing_chunks: bool,
}

impl MapQuery {
    pub(crate) fn from_request(request: &ExplorationMapRequest<'_>) -> Self {
        Self {
            origin: request.origin,
            destination: request.destination.to_owned(),
            decoration: request.decoration.to_owned(),
            zoom: request.zoom,
            search_radius: request.search_radius,
            skip_existing_chunks: request.skip_existing_chunks,
        }
    }

    fn as_request(&self) -> ExplorationMapRequest<'_> {
        ExplorationMapRequest {
            origin: self.origin,
            destination: &self.destination,
            decoration: &self.decoration,
            zoom: self.zoom,
            search_radius: self.search_radius,
            skip_existing_chunks: self.skip_existing_chunks,
        }
    }
}

pub(crate) type ChestMaps = BTreeMap<MapQuery, Option<PreparedMap>>;

struct Job {
    search: Search,
    query: MapQuery,
    done: Sender<PreparedQuery>,
}

type PreparedQuery = (MapQuery, Option<PreparedMap>);

impl Job {
    fn run(self) {
        let prepared = self.search.prepare(&self.query.as_request());
        let _ = self.done.send((self.query, prepared));
    }
}

struct DiscardSlots<'a>(&'a [mc_bamboo_protocol::item::ItemStack]);

impl LootContainer for DiscardSlots<'_> {
    fn slot_count(&self) -> usize {
        self.0.len()
    }
    fn is_slot_empty(&self, slot: usize) -> bool {
        self.0[slot].is_empty()
    }
    fn set_slot(&mut self, _: usize, _: LootStack) {}
}

fn next_query(region: &Region, request: &OpenChest, prepared: &ChestMaps) -> Option<MapQuery> {
    let (player, luck) = container_loot::opener_context(region, Some(request.player));
    let mut tables = Vec::new();
    for (pos, loot) in &request.tables {
        if let Some(entry) = region
            .containers
            .get(pos)
            .filter(|entry| entry.loot_table.is_some())
            && let Ok(table) = region.global.data.loot.table(&loot.table)
        {
            tables.push((pos, loot, table, &entry.slots[..]));
        }
    }
    // 按实际解包顺序在复制的随机序列上求值。先等前一张地图，再确定共用序列的下一格。
    // Evaluate on copied streams in unpack order. Resolve each earlier map before
    // selecting another map from the same random stream.
    let sequences = region.loot_sequences.fork_named(
        tables
            .iter()
            .filter(|(_, loot, _, _)| loot.seed == 0)
            .filter_map(|(_, _, table, _)| table.random_sequence()),
    );
    let fallback = mc_bamboo_blocks::LegacyRandom::new(0);
    let missing = RefCell::new(None);
    let capture = |request: &ExplorationMapRequest<'_>| {
        let query = MapQuery::from_request(request);
        if let Some(prepared) = prepared.get(&query) {
            return prepared.as_ref().map(|map| ExplorationMapResult {
                map_id: 0,
                target_x: map.target.x,
                target_z: map.target.z,
            });
        }
        missing.borrow_mut().get_or_insert(query);
        None
    };
    let mut level = ChunkLevel::new(&region.chunks, &region.global, region.facts)
        .with_entities(&region.players, &region.entities);
    level.explorer = Some(&capture);
    for (pos, loot, table, slots) in tables {
        if loot.seed == 0 && table.random_sequence().is_none() {
            continue;
        }
        let params = ChestParams {
            pos: (pos.x, pos.y, pos.z),
            player: player.clone(),
            luck,
            level: &level,
        };
        let _ = chest_loot(
            &loot.table,
            &mut DiscardSlots(slots),
            &params,
            loot.seed,
            Some(&sequences),
            &fallback,
        );
        if missing.borrow().is_some() {
            break;
        }
    }
    missing.into_inner()
}

#[derive(Default)]
pub(crate) struct ChestSearches {
    queue: VecDeque<OpenChest>,
    active: Option<(OpenChest, Receiver<PreparedQuery>)>,
    ready: Option<(OpenChest, bool)>,
    prepared: ChestMaps,
    /// 每份活带着提交它的线程（主控）绑着的那个世界的标签和启动表。
    ///
    /// Each job carries the tags and startup registries of the world its submitter (the
    /// master) is bound to.
    worker: Option<Sender<(mc_bamboo_data::world_data::Carried, Job)>>,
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
            let (send, receive) = mpsc::channel::<(mc_bamboo_data::world_data::Carried, Job)>();
            match std::thread::Builder::new()
                .name("exploration-maps".into())
                .spawn(move || {
                    while let Ok((world, job)) = receive.recv() {
                        // 每份活绑一次提交方的世界，干完就放。
                        // Bind the submitter's world once per job and let go afterwards.
                        let _bound = world.bind();
                        job.run();
                    }
                }) {
                Ok(_) => self.worker = Some(send),
                Err(error) => tracing::warn!(%error, "could not start exploration map worker"),
            }
        }
        let sent = self.worker.as_ref().is_some_and(|worker| {
            worker
                .send((mc_bamboo_data::world_data::carry(), job))
                .is_ok()
        });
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
            let success = match receiver.try_recv() {
                Ok((query, prepared)) => {
                    searches.prepared.insert(query, prepared);
                    Some(true)
                }
                Err(TryRecvError::Disconnected) => {
                    tracing::warn!("exploration map worker stopped before returning a result");
                    Some(false)
                }
                Err(TryRecvError::Empty) => None,
            };
            if let Some(success) = success
                && let Some((request, _)) = searches.active.take()
            {
                searches.ready = Some((request, success));
            }
        }
        if searches.active.is_none()
            && searches.ready.is_none()
            && let Some(request) = searches.queue.pop_front()
        {
            searches.prepared.clear();
            searches.ready = Some((request, true));
        }
        let Some((request, success)) = searches.ready.take() else {
            return;
        };
        let Some(id) = self.islands.island_of_player(request.player) else {
            return;
        };
        let Some(island) = self.islands.get(id) else {
            searches.ready = Some((request, success));
            return;
        };
        if !matches_open(&island.region, &request) {
            return;
        }
        let query = success
            .then(|| next_query(&island.region, &request, &searches.prepared))
            .flatten();
        if let Some(query) = query {
            if self
                .islands
                .away_ids()
                .iter()
                .any(|&id| crate::island::dim_of(id) == request.dim)
            {
                searches.ready = Some((request, success));
                return;
            }
            let config = self.master.global.world_gen.for_dimension(request.dim);
            let claims = &mut self.master.exploration_trades;
            let mut loaded = claims.known_in_memory(request.dim);
            loaded.extend(
                self.islands
                    .parked()
                    .filter(|island| island.region.dim == request.dim)
                    .flat_map(|island| {
                        let chunks = &island.region.chunks;
                        chunks
                            .loaded_unordered()
                            .map(move |pos| (pos, chunks.chunk(pos).archive().structures.clone()))
                    }),
            );
            let reader = self
                .master
                .host
                .get(request.dim)
                .and_then(|host| host.io())
                .map(|io| io.structure_reader());
            let (done, receiver) = mpsc::channel();
            if searches.submit(Job {
                search: Search::new(
                    &self.generation_caches,
                    config,
                    loaded,
                    reader,
                    claims.claims_sender(),
                ),
                query,
                done,
            }) {
                searches.active = Some((request, receiver));
            } else {
                searches.ready = Some((request, false));
            }
            return;
        }
        let Some(island) = self.islands.get_mut(id) else {
            return;
        };
        crate::menu::open_block_with_exploration_maps(
            &mut island.region,
            request.player,
            request.pos,
            &mut searches.prepared,
            self.master.global.maps_mut(),
        );
        searches.prepared.clear();
        self.publish_global();
    }
}
