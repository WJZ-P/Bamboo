//! 制图师报价延迟到地图准备完毕；同一主控按顺序认领起点。
//! Cartographer offers wait for maps while the master serializes structure claims.

use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
};

use mc_bamboo_blocks::entity::{
    EntityKind,
    mob::{MobType, villager::Villager},
};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::dimension::DimensionFacts;
use mc_bamboo_loot::{
    ExplorationMapRequest, ExplorationMapResult, LevelView, Position, RandomSequences,
    trade::{GeneratedOffer, TradeParams, TradeSet, add_offers_from_trade_set_with_level},
};
use mc_bamboo_nbt::Tag;
use mc_bamboo_storage::chunk_io::{StructureReader, StructuresOnDisk};
use mc_bamboo_world::{director::Owner, ticket::ChunkStatus};

use crate::{inbound::PlayerId, region::Region, world::World, world_options::WorldGenConfig};

use super::PreparedMap;

const MAP_ID: &str = "minecraft:map_id";

/// 岛发送的制图师开菜单请求，由主控按收到的顺序处理。
/// A cartographer request queued on the master in arrival order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OpenTrade {
    pub(crate) player: PlayerId,
    pub(crate) villager: i32,
    pub(crate) dim: DimId,
    pub(crate) main_hand: bool,
    pub(crate) menu_counter: i32,
    pub(crate) level_up: Option<i32>,
}

impl OpenTrade {
    pub(crate) fn same_job(&self, other: &Self) -> bool {
        if let Some(level) = self.level_up {
            return self.dim == other.dim
                && self.villager == other.villager
                && other.level_up == Some(level);
        }
        self == other
    }
}

pub(crate) fn should_defer(region: &Region, villager: &Villager) -> bool {
    villager.offers.is_none()
        && needs_maps(
            region.global.world_gen.generate_structures,
            villager.profession,
            villager.level,
        )
}

pub(crate) fn needs_maps(generate_structures: bool, profession: i32, level: i32) -> bool {
    level >= 2
        && generate_structures
        && mc_bamboo_data::villager::profession(profession)
            .is_some_and(|profession| profession.name == "minecraft:cartographer")
}

pub(super) struct Claim {
    dim: DimId,
    chunk: ChunkPos,
    structure: String,
    generated: Option<Tag>,
    initial: Option<Vec<u8>>,
    done: Sender<Result<bool, String>>,
}

struct Generated {
    offers: Vec<GeneratedOffer>,
    maps: Vec<PreparedMap>,
    sequences: RandomSequences,
}

pub(super) struct Search {
    _caches: Arc<crate::worldgen_structures::CacheOwner>,
    config: WorldGenConfig,
    loaded: BTreeMap<ChunkPos, Option<Tag>>,
    reader: Option<StructureReader>,
    claims: Sender<Claim>,
    maps: RefCell<Vec<PreparedMap>>,
    /// 交易里的标签和按名字的引用要看的那一代；只定位结构的搜索用内置的。
    ///
    /// The generation tags and references by name in trades resolve in; a search that
    /// only locates structures uses the built-in one.
    loot: Arc<mc_bamboo_loot::LootData>,
}

impl Search {
    pub(super) fn new(
        caches: &crate::worldgen_structures::WorldCaches,
        config: WorldGenConfig,
        loaded: BTreeMap<ChunkPos, Option<Tag>>,
        reader: Option<StructureReader>,
        claims: Sender<Claim>,
    ) -> Self {
        Self {
            _caches: caches.background(),
            config,
            loaded,
            reader,
            claims,
            maps: RefCell::new(Vec::new()),
            loot: mc_bamboo_loot::LootData::built_in().clone(),
        }
    }

    /// 换成发起请求时世界的那一代。
    ///
    /// Use the generation the world had when the request was made.
    fn in_generation(mut self, loot: Arc<mc_bamboo_loot::LootData>) -> Self {
        self.loot = loot;
        self
    }

    fn read(&self, pos: ChunkPos) -> Result<Option<Option<Cow<'_, Tag>>>, String> {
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
    }

    fn claim(
        &self,
        chunk: ChunkPos,
        structure: &str,
        generated: Option<Tag>,
    ) -> Result<bool, String> {
        let (done, result) = mpsc::channel();
        let initial = if self.reader.is_some() {
            generated
                .as_ref()
                .map(|tag| self.encode_start(chunk, tag))
                .transpose()?
        } else {
            None
        };
        self.claims
            .send(Claim {
                dim: self.config.dimension,
                chunk,
                structure: structure.to_owned(),
                generated,
                initial,
                done,
            })
            .map_err(|error| error.to_string())?;
        result.recv().map_err(|error| error.to_string())?
    }

    fn encode_start(&self, pos: ChunkPos, tag: &Tag) -> Result<Vec<u8>, String> {
        let column = crate::chunk_generator::initial_column(&self.config)?;
        mc_bamboo_storage::chunk_nbt::encode_bytes(
            &column,
            &mc_bamboo_storage::chunk_nbt::ChunkEncodeExtra {
                chunk_pos: pos,
                status: Some(ChunkStatus::StructureStarts),
                structures: Some(tag.clone()),
                ..Default::default()
            },
        )
        .map_err(|error| error.to_string())
    }

    fn claim_origin(&self, origin: BlockPos, destination: &[String]) -> Result<(), String> {
        use mc_bamboo_storage::chunk_nbt::field;
        use mc_bamboo_worldgen::structure::{save::load_start, start::BoundingBox};

        let Some(Some(tag)) = self.read(origin.chunk())? else {
            return Ok(());
        };
        let Some(Tag::Compound(references)) = field(&tag, "References") else {
            return Ok(());
        };
        for (name, positions) in references {
            let normalized = if name.contains(':') {
                Cow::Borrowed(name.as_str())
            } else {
                Cow::Owned(format!("minecraft:{name}"))
            };
            if !destination.iter().any(|wanted| wanted == &*normalized) {
                continue;
            }
            let Tag::LongArray(positions) = positions else {
                continue;
            };
            for &packed in positions {
                let pos = ChunkPos::new(packed as i32, (packed >> 32) as i32);
                let Some(Some(source)) = self.read(pos)? else {
                    continue;
                };
                let Some(starts) = field(&source, "starts") else {
                    continue;
                };
                let Some(start) = field(starts, &normalized)
                    .or_else(|| field(starts, name))
                    .and_then(load_start)
                else {
                    continue;
                };
                if start.pieces.is_empty() {
                    continue;
                }
                let mut bounds = BoundingBox::union(start.pieces.iter().map(|piece| piece.bb));
                if crate::worldgen_structures::adapts_terrain(&start.structure) {
                    bounds.min_x = bounds.min_x.saturating_sub(12);
                    bounds.min_y = bounds.min_y.saturating_sub(12);
                    bounds.min_z = bounds.min_z.saturating_sub(12);
                    bounds.max_x = bounds.max_x.saturating_add(12);
                    bounds.max_y = bounds.max_y.saturating_add(12);
                    bounds.max_z = bounds.max_z.saturating_add(12);
                }
                if bounds.contains(origin.x, origin.y, origin.z) {
                    if start.references < 1 {
                        self.claim(pos, &normalized, None)?;
                    }
                    return Ok(());
                }
            }
        }
        Ok(())
    }
    pub(super) fn prepare(&self, request: &ExplorationMapRequest<'_>) -> Option<PreparedMap> {
        let destination = mc_bamboo_data::expand_structure_map_destination(request.destination)?;
        let origin = BlockPos::new(request.origin.0, request.origin.1, request.origin.2);
        if request.skip_existing_chunks
            && let Err(error) = self.claim_origin(origin, &destination)
        {
            tracing::warn!(%error, ?origin, "could not claim structure at explorer map origin");
            return None;
        }
        let claim = |pos, name: &str, generated| self.claim(pos, name, generated);
        let (target, _) = crate::worldgen_structures::locate_structure_search(
            &self.config,
            &destination,
            origin,
            request.search_radius,
            |pos| self.read(pos),
            request
                .skip_existing_chunks
                .then_some(&claim as &crate::worldgen_structures::ClaimStart<'_>),
        )?;
        let facts = DimensionFacts::of(self.config.dimension);
        let chunks = mc_bamboo_world::store::ChunkStore::loaded_for(facts);
        let biomes = crate::biome_lookup::LevelBiomes::new(&chunks, &self.config);
        let data = super::prepare_exploration_map(
            facts.key,
            self.config.sea_level(),
            |x, y, z| Some(biomes.biome(BlockPos::new(x, y, z)) as i32),
            request,
            target,
        );
        Some(PreparedMap { target, data })
    }
}

impl LevelView for Search {
    fn loot_data(&self) -> &mc_bamboo_loot::LootData {
        &self.loot
    }

    fn is_loaded(&self, x: i32, _: i32, z: i32) -> Option<bool> {
        Some(self.loaded.contains_key(&ChunkPos::new(x >> 4, z >> 4)))
    }

    fn block_state(&self, _: i32, _: i32, _: i32) -> Option<mc_bamboo_blocks::BlockState> {
        None
    }

    fn biome(&self, _: i32, _: i32, _: i32) -> Option<i32> {
        None
    }

    fn can_see_sky(&self, _: i32, _: i32, _: i32) -> Option<bool> {
        None
    }

    fn is_raining(&self) -> Option<bool> {
        None
    }

    fn is_thundering(&self) -> Option<bool> {
        None
    }

    fn day_time(&self) -> Option<i64> {
        None
    }

    fn game_time(&self) -> Option<i64> {
        None
    }

    fn dimension(&self) -> Option<&'static str> {
        Some(self.config.dimension.key())
    }

    fn exploration_map(
        &self,
        request: &ExplorationMapRequest<'_>,
    ) -> mc_bamboo_loot::Result<Option<ExplorationMapResult>> {
        let Some(prepared) = self.prepare(request) else {
            return Ok(None);
        };
        let target = prepared.target;
        let mut maps = self.maps.borrow_mut();
        let map_id = maps.len() as i32;
        maps.push(prepared);
        Ok(Some(ExplorationMapResult {
            map_id,
            target_x: target.x,
            target_z: target.z,
        }))
    }
}

struct Worker {
    search: Search,
    sets: Vec<TradeSet>,
    params: TradeParams,
    sequences: RandomSequences,
    done: Sender<Generated>,
}

impl Worker {
    fn run(self) {
        let mut offers = Vec::new();
        for set in self.sets {
            let fallback = mc_bamboo_blocks::LegacyRandom::new(0);
            let _ = add_offers_from_trade_set_with_level(
                &set,
                &self.params,
                Some(&self.search),
                Some(&self.sequences),
                &fallback,
                &mut offers,
            );
        }
        let _ = self.done.send(Generated {
            offers,
            maps: self.search.maps.into_inner(),
            sequences: self.sequences,
        });
    }
}

struct InFlight {
    request: OpenTrade,
    profession: i32,
    level: i32,
    result: Receiver<Generated>,
}

struct DiskClaim {
    done: Sender<Result<bool, String>>,
    result: Receiver<Result<bool, String>>,
    propagate: Option<(DimId, ChunkPos, String)>,
}

struct Claims {
    submit: Sender<Claim>,
    receive: Receiver<Claim>,
}

impl Default for Claims {
    fn default() -> Self {
        let (submit, receive) = mpsc::channel();
        Self { submit, receive }
    }
}

#[derive(Default)]
pub(crate) struct TradeSearches {
    queue: VecDeque<OpenTrade>,
    /// 每份活带着提交它的线程（主控）绑着的那个世界的标签和启动表。
    ///
    /// Each job carries the tags and startup registries of the world its submitter (the
    /// master) is bound to.
    worker: Option<Sender<(mc_bamboo_data::world_data::Carried, Worker)>>,
    active: Option<InFlight>,
    ready: Option<(OpenTrade, i32, i32, Generated)>,
    claims: Option<Claims>,
    claim: Option<Claim>,
    disk: Option<DiskClaim>,
    staged_claims: BTreeMap<(DimId, ChunkPos), BTreeSet<String>>,
    without_storage: BTreeMap<(DimId, ChunkPos), Tag>,
}

impl TradeSearches {
    pub(super) fn claims_sender(&mut self) -> Sender<Claim> {
        self.claims
            .get_or_insert_with(Claims::default)
            .submit
            .clone()
    }

    pub(super) fn known_in_memory(&self, dim: DimId) -> BTreeMap<ChunkPos, Option<Tag>> {
        self.without_storage
            .iter()
            .filter(|&(&(found, _), _)| found == dim)
            .map(|(&(_, pos), tag)| (pos, Some(tag.clone())))
            .collect()
    }
}

fn valid_player(region: &Region, request: OpenTrade, position: Vec3) -> bool {
    region.dim == request.dim
        && region.links.is_open(request.player)
        && region.players.get(&request.player).is_some_and(|player| {
            player.container_counter == request.menu_counter
                && crate::interaction::within_block_interaction_range(
                    player.position(),
                    player.eye_height(),
                    player
                        .attributes
                        .value(mc_bamboo_data::registries::attribute::ENTITY_INTERACTION_RANGE),
                    BlockPos::containing(position),
                    3.0,
                )
        })
}

fn villager(region: &Region, id: i32) -> Option<(Villager, Vec3)> {
    let entity = region.entities.get(id)?;
    let EntityKind::Mob(mob) = entity.kind else {
        return None;
    };
    (mob.mob_type == MobType::Villager).then_some((mob.villager, entity.position))
}

impl World {
    /// 落地已完成报价和认领，启动下一次查找时仍保留同一所有者。
    /// Apply completed offers and claims before starting the next search.
    pub(crate) fn poll_exploration_trades(&mut self) {
        let mut work = std::mem::take(&mut self.master.exploration_trades);
        for request in std::mem::take(&mut self.master.global.exploration_trades) {
            if !work
                .active
                .as_ref()
                .is_some_and(|active| active.request.same_job(&request))
                && !work
                    .ready
                    .as_ref()
                    .is_some_and(|(ready, ..)| ready.same_job(&request))
                && !work.queue.iter().any(|other| request.same_job(other))
            {
                work.queue.push_back(request);
            }
        }
        work.staged_claims.retain(|&(dim, chunk), names| {
            for name in names.iter() {
                if self.claim_loaded_structure(dim, chunk, name).is_none() {
                    return self
                        .master
                        .host
                        .get(dim)
                        .is_some_and(|host| host.director().owner_at(chunk).is_some());
                }
            }
            false
        });
        self.poll_trade_claim(&mut work);
        if let Some(active) = &work.active {
            match active.result.try_recv() {
                Ok(generated) => {
                    work.ready = Some((active.request, active.profession, active.level, generated));
                    work.active = None;
                }
                Err(TryRecvError::Disconnected) => {
                    tracing::warn!("explorer trade worker stopped without an answer");
                    work.active = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some((request, profession, level, generated)) = work.ready.take() {
            let owner = self
                .islands
                .parked()
                .find(|island| {
                    island.region.dim == request.dim
                        && island.region.entities.public_at(request.villager).is_some()
                })
                .map(|island| island.id);
            if let Some(owner) = owner {
                self.finish_exploration_trade(owner, request, profession, level, generated);
            } else if self
                .islands
                .away_ids()
                .iter()
                .any(|id| crate::island::dim_of(*id) == request.dim)
            {
                work.ready = Some((request, profession, level, generated));
            }
        }
        if work.active.is_none()
            && work.ready.is_none()
            && let Some(request) = work.queue.front()
            && !self
                .islands
                .away_ids()
                .iter()
                .any(|id| crate::island::dim_of(*id) == request.dim)
            && let Some(request) = work.queue.pop_front()
        {
            work.active = self.start_exploration_trade(request, &mut work);
        }
        self.master.exploration_trades = work;
    }

    fn finish_exploration_trade(
        &mut self,
        owner: mc_bamboo_world::director::RegionId,
        request: OpenTrade,
        profession: i32,
        level: i32,
        generated: Generated,
    ) {
        let Some(island) = self.islands.get_mut(owner) else {
            return;
        };
        let region = &mut island.region;
        region.loot_sequences.accept_named(generated.sequences);
        let Some((villager, pos)) = villager(region, request.villager) else {
            return;
        };
        if villager.profession != profession
            || (request.level_up.is_none()
                && (villager.level != level || villager.offers.is_some()))
            || (request.level_up.is_some() && villager.pending_offer_level != Some(level))
        {
            return;
        }
        let maps = self.master.global.maps_mut();
        let ids: Vec<_> = generated
            .maps
            .into_iter()
            .map(|prepared| {
                let id = maps.next_map_id();
                maps.insert(id, prepared.data);
                id
            })
            .collect();
        let mut offers: Vec<_> = generated
            .offers
            .into_iter()
            .filter_map(|mut offer| {
                if let Some(id) = offer
                    .result
                    .component(MAP_ID)
                    .and_then(serde_json::Value::as_u64)
                {
                    offer
                        .result
                        .set_component(MAP_ID, (*ids.get(id as usize)?).into());
                }
                crate::merchant::generated_offer_to_merchant(&offer)
            })
            .collect();
        use mc_bamboo_blocks::entity::hooks::{self, Subject};
        if region.entities.hooks.mask & hooks::ACQUIRE != 0
            && let Some(merchant) = region.entities.public_at(request.villager)
        {
            region
                .entities
                .hooks
                .filter_offers(Subject::published(merchant), &mut offers);
        }
        let mut next_tier = None;
        region.entities.with_mut(request.villager, |entity| {
            if let EntityKind::Mob(mob) = &mut entity.kind {
                if request.level_up.is_some() {
                    mob.villager
                        .offers
                        .get_or_insert_with(Vec::new)
                        .extend(offers);
                    next_tier = (mob.villager.level > level).then_some(level + 1);
                    mob.villager.pending_offer_level = next_tier;
                } else {
                    mob.villager.offers = Some(offers);
                }
            }
        });
        if request.level_up.is_some() {
            if let Some(player) = villager.trading_player {
                crate::merchant::refresh_trading_screen(region, PlayerId(player), request.villager);
            }
            if let Some(next_tier) = next_tier {
                self.master.global.exploration_trades.push(OpenTrade {
                    level_up: Some(next_tier),
                    ..request
                });
            }
        } else if valid_player(region, request, pos) {
            let _ = crate::merchant::interact(
                region,
                request.player,
                request.villager,
                request.main_hand,
            );
        }
        self.publish_global();
    }

    fn claim_loaded_structure(&mut self, dim: DimId, chunk: ChunkPos, name: &str) -> Option<bool> {
        let island = self
            .islands
            .get_mut(self.islands.island_of_chunk_in(dim, chunk)?)?;
        let region = &mut island.region;
        if !region.chunks.is_loaded(chunk) {
            return None;
        }
        let mut tag = match region.chunks.chunk(chunk).archive().structures.clone() {
            Some(tag) => tag,
            None if !region.chunks.is_loaded_mode() => return None,
            None => return Some(false),
        };
        let claimed = mc_bamboo_storage::chunk_nbt::claim_structure_start(&mut tag, name);
        if claimed && region.chunks.set_structures(chunk, tag) {
            region.dirty.mark(chunk);
        }
        Some(claimed)
    }

    fn poll_trade_claim(&mut self, work: &mut TradeSearches) {
        if let Some(disk) = work.disk.take() {
            match disk.result.try_recv() {
                Ok(result) => {
                    if matches!(result, Ok(true))
                        && let Some((dim, chunk, name)) = disk.propagate
                        && self.claim_loaded_structure(dim, chunk, &name).is_none()
                    {
                        work.staged_claims
                            .entry((dim, chunk))
                            .or_default()
                            .insert(name);
                    }
                    let _ = disk.done.send(result);
                }
                Err(TryRecvError::Disconnected) => {
                    let _ = disk
                        .done
                        .send(Err("structure write did not complete".to_owned()));
                }
                Err(TryRecvError::Empty) => {
                    work.disk = Some(disk);
                }
            }
            return;
        }
        let Some(mut claim) = work
            .claim
            .take()
            .or_else(|| work.claims.as_ref()?.receive.try_recv().ok())
        else {
            return;
        };
        let dim = claim.dim;
        if let Some(claimed) = self.claim_loaded_structure(dim, claim.chunk, &claim.structure) {
            let _ = claim.done.send(Ok(claimed));
            return;
        }
        let Some(host) = self.master.host.get(dim) else {
            return;
        };
        let owner = host.director().owner_at(claim.chunk);
        if matches!(
            owner,
            Some(
                Owner::Region(_)
                    | Owner::Delivering
                    | Owner::Reclaiming
                    | Owner::Saving
                    | Owner::Draining
            )
        ) {
            work.claim = Some(claim);
            return;
        }
        // 仅有生成阶段票的区块可能一直不交付。先认领存档，补写正在生成的副本。
        // A generation-only ticket may never deliver its column. Claim on disk and
        // carry the change over to an assembled column if one is delivered.
        let propagate =
            (owner == Some(Owner::Pipeline)).then(|| (dim, claim.chunk, claim.structure.clone()));
        if let Some(io) = host.io() {
            let result = io.claim_structure(claim.chunk, claim.structure, claim.initial);
            work.disk = Some(DiskClaim {
                done: claim.done,
                result,
                propagate,
            });
        } else {
            let key = (dim, claim.chunk);
            if let Some(generated) = claim.generated.take() {
                work.without_storage.entry(key).or_insert(generated);
            }
            let claimed = work.without_storage.get_mut(&key).is_some_and(|tag| {
                mc_bamboo_storage::chunk_nbt::claim_structure_start(tag, &claim.structure)
            });
            if claimed && let Some((dim, chunk, name)) = propagate {
                work.staged_claims
                    .entry((dim, chunk))
                    .or_default()
                    .insert(name);
            }
            let _ = claim.done.send(Ok(claimed));
        }
    }

    fn start_exploration_trade(
        &self,
        request: OpenTrade,
        work: &mut TradeSearches,
    ) -> Option<InFlight> {
        let region = if request.level_up.is_some() {
            &self
                .islands
                .parked()
                .find(|island| {
                    island.region.dim == request.dim
                        && island.region.entities.public_at(request.villager).is_some()
                })?
                .region
        } else {
            &self
                .islands
                .get(self.islands.island_of_player(request.player)?)?
                .region
        };
        let (villager, pos) = villager(region, request.villager)?;
        let level = request.level_up.unwrap_or(villager.level);
        if request.level_up.is_none()
            && (!valid_player(region, request, pos) || !should_defer(region, &villager))
        {
            return None;
        }
        if request.level_up.is_some() && villager.pending_offer_level != Some(level) {
            return None;
        }
        let profession = mc_bamboo_data::villager::profession(villager.profession)?;
        let last = level.clamp(1, 5) as usize;
        let first = if request.level_up.is_some() {
            last - 1
        } else {
            0
        };
        let sets: Vec<_> = profession.trade_sets_by_level[first..last]
            .iter()
            .filter_map(|name| region.global.data.loot.scope(|| TradeSet::parse(name)).ok())
            .collect();
        let sequences = region
            .loot_sequences
            .fork_named(sets.iter().filter_map(|set| set.random_sequence.as_deref()));
        let mut loaded = work.known_in_memory(request.dim);
        for island in self
            .islands
            .parked()
            .filter(|island| island.region.dim == request.dim)
        {
            let chunks = &island.region.chunks;
            loaded.extend(
                chunks
                    .loaded_unordered()
                    .map(|pos| (pos, chunks.chunk(pos).archive().structures.clone())),
            );
        }
        let (done, result) = mpsc::channel();
        let worker = Worker {
            search: Search::new(
                &self.generation_caches,
                region.global.world_gen.for_dimension(request.dim),
                loaded,
                self.master
                    .host
                    .get(request.dim)
                    .and_then(|host| host.io())
                    .map(|io| io.structure_reader()),
                work.claims_sender(),
            )
            .in_generation(region.global.data.loot.clone()),
            sets,
            params: TradeParams {
                world_seed: region.loot_sequences.world_seed(),
                origin: Position::new(pos.x, pos.y, pos.z),
                villager_type: mc_bamboo_data::villager::type_name(villager.kind)
                    .unwrap_or(mc_bamboo_data::villager::DEFAULT_TYPE),
            },
            sequences,
            done,
        };
        if work.worker.is_none() {
            let (send, receive) = mpsc::channel::<(mc_bamboo_data::world_data::Carried, Worker)>();
            if let Err(error) = std::thread::Builder::new()
                .name("explorer-trades".into())
                .spawn(move || {
                    while let Ok((world, worker)) = receive.recv() {
                        // 每份活绑一次提交方的世界，干完就放。
                        // Bind the submitter's world once per job and let go afterwards.
                        let _bound = world.bind();
                        worker.run();
                    }
                })
            {
                tracing::warn!(%error, "could not start explorer trade worker");
                return None;
            }
            work.worker = Some(send);
        }
        if work.worker.as_ref().is_some_and(|send| {
            send.send((mc_bamboo_data::world_data::carry(), worker))
                .is_ok()
        }) {
            Some(InFlight {
                request,
                profession: villager.profession,
                level,
                result,
            })
        } else {
            work.worker = None;
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk_generator::{ChunkGenerator, NoiseGenerator};

    #[test]
    fn unfinished_columns_and_saved_structure_starts_use_world_plains() {
        let dir = crate::world::tests::D6TempDir::new("start-biomes");
        let folder = dir.0.join("datapacks");
        let pack = folder.join("first");
        let biomes = pack.join("data/probe/worldgen/biome");
        std::fs::create_dir_all(&biomes).unwrap();
        std::fs::write(
            pack.join("pack.mcmeta"),
            r#"{"pack":{"description":"x","min_format":121,"max_format":121}}"#,
        )
        .unwrap();
        let (_, plains) = mc_bamboo_data::world_registries::CORE_FILES
            .iter()
            .find(|(name, _)| *name == "minecraft/worldgen/biome/plains.json")
            .unwrap();
        std::fs::write(biomes.join("aaa.json"), plains).unwrap();
        let data = crate::datapack::PackState::open(Some(folder), &Default::default(), 2)
            .unwrap()
            .data;
        let _bound = data.bind();
        let mut config = WorldGenConfig::default();
        config.bind_generation(data.generation.as_ref(), true);
        let pos = ChunkPos::new(2, -3);
        let id = mc_bamboo_data::registries::biome::PLAINS as u32 + 1;
        for dim in [DimId::Overworld, DimId::Nether, DimId::End] {
            let config = config.for_dimension(dim);
            let generator = NoiseGenerator::new(config.clone());
            let output = generator.generate(
                ChunkStatus::StructureStarts,
                pos,
                None,
                None,
                &[],
                Default::default(),
            );
            let column = output.column.chunk_column();
            assert!(
                column
                    .chunk()
                    .sections()
                    .iter()
                    .all(|s| s.biomes().get(0) == id)
            );
            assert_eq!(column.chunk().archive().status, ChunkStatus::Empty);
            let caches = crate::worldgen_structures::WorldCaches::new(&config);
            let search = Search::new(&caches, config, BTreeMap::new(), None, mpsc::channel().0);
            let start = search.encode_start(pos, &Tag::Compound(vec![])).unwrap();
            let facts = DimensionFacts::of(dim);
            let decoded = mc_bamboo_storage::chunk_nbt::decode_bytes_in(
                &start,
                mc_bamboo_world::LevelHeight::of(facts),
                facts.has_skylight,
            )
            .unwrap();
            assert_eq!(decoded.persisted_status, ChunkStatus::StructureStarts);
            assert!(
                decoded
                    .column
                    .chunk()
                    .sections()
                    .iter()
                    .all(|s| s.biomes().get(0) == id)
            );
        }
    }
}
