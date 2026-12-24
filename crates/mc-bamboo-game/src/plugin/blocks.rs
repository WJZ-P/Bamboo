//! 写方块、模板、群系和地图（1.4）。
//! 任何线程都能问的那些在 [`facts`] 里实现 `BlocksAnywhere`，`World::install_plugins` 用
//! `hooks.serve_blocks` 交进去。
//!
//! Block writes, structures, biomes and maps (1.4). What any thread may ask implements
//! `BlocksAnywhere` in [`facts`], handed over by `hooks.serve_blocks` in `World::install_plugins`.
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use super::*;
use crate::{links::IslandTask, map::MapIndex};
use mc_bamboo_data::world_data::WorldData;
use mc_bamboo_plugin::{BlocksContext, MapRect, Receipt};

mod edit;
mod facts;
pub(crate) mod feedback;
pub(crate) mod ghosts;
pub(crate) mod place;
mod template;

/// 每个插件同时最多有几次放置在排队。 / Placements one plugin may have pending.
const PENDING: u32 = 64;

/// 交给主控的事，下一刻开头照做。 / Work for the master, done at the start of the next tick.
pub(crate) enum Message {
    Place(Arc<place::Plan>, Receipt),
    /// 一座岛这一刻把一块做到了哪一步。 / The step an island took a chunk to this tick.
    Report {
        job: u64,
        chunk: mc_bamboo_core::ChunkPos,
        step: place::Step,
    },
    Deliver(IslandTask),
    NewMap(i32),
    PaintMap(i32, MapRect, Box<[u8]>),
}

/// 全部岛和主控共用的一份。 / Shared by every island and the master.
pub(crate) struct Shared {
    structures: template::Structures,
    maps: MapIndex,
    roster: Arc<Roster>,
    queue: Mutex<Vec<Message>>,
    /// `queue` 里有东西。空着的时候主控每刻只看这一眼。
    /// Something is queued; the only thing the master looks at in an idle tick.
    waiting: AtomicBool,
    /// 有插件用过假方块，停用插件时才要去撤。 / Some plugin has shown false blocks.
    ghosts: AtomicBool,
    pending: Mutex<HashMap<usize, u32>>,
    /// 正在关服，不再收新的放置。 / Shutting down; no more placements are taken.
    closed: AtomicBool,
    /// 开服时的标签和注册表，给没有绑定的线程用。 / Tags and registries of startup, for unbound threads.
    data: WorldData,
    /// 悬空站不住的状态，第一次有人问才算。 / States that need support, worked out on first use.
    support: OnceLock<Box<[u64]>>,
}

impl Shared {
    pub(crate) fn new(maps: MapIndex, roster: Arc<Roster>) -> Self {
        Self {
            structures: template::Structures::default(),
            maps,
            roster,
            queue: Mutex::default(),
            waiting: AtomicBool::new(false),
            ghosts: AtomicBool::new(false),
            pending: Mutex::default(),
            closed: AtomicBool::new(false),
            data: mc_bamboo_data::world_data::current().unwrap_or_else(WorldData::built_in),
            support: OnceLock::new(),
        }
    }

    pub(crate) fn push(&self, message: Message) {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        queue.push(message);
        self.waiting.store(true, Ordering::Release);
    }

    fn deliver(&self, task: IslandTask) -> Result<(), Status> {
        self.push(Message::Deliver(task));
        Ok(())
    }

    /// 取走排着的，没有时只读一次标志。 / Take what is queued; one flag read when nothing is.
    pub(crate) fn take(&self) -> Vec<Message> {
        if !self.waiting.load(Ordering::Acquire) {
            return Vec::new();
        }
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        self.waiting.store(false, Ordering::Release);
        std::mem::take(&mut queue)
    }

    fn online(&self, player: PlayerId) -> bool {
        self.roster.is_online(player)
    }

    fn note_ghosts(&self) {
        self.ghosts.store(true, Ordering::Relaxed);
    }

    /// 排一次放置，太多了就不收。 / Queue a placement unless the plugin has too many.
    fn request(&self, plan: place::Plan, receipt: Receipt) -> Result<(), Status> {
        if self.closed.load(Ordering::Acquire) {
            return Err(fail!(UNAVAILABLE, "the server is stopping"));
        }
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let count = pending.entry(receipt.plugin()).or_default();
        if *count >= PENDING {
            return Err(fail!(
                REFUSED,
                "this plugin already has {PENDING} structures being placed"
            ));
        }
        *count += 1;
        drop(pending);
        self.push(Message::Place(Arc::new(plan), receipt));
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn keeps(&self, plugin: usize, structure: Handle) -> bool {
        self.structures.get(plugin, structure).is_ok()
    }

    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    /// 一次放置有了结果。 / A placement was settled.
    pub(crate) fn settled(&self, plugin: usize) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = pending.get_mut(&plugin) {
            *count = count.saturating_sub(1);
        }
    }

    /// 收回停用的插件的模板；用过假方块时返回撤掉它们的那件事。
    /// Reclaim what disabled plugins hold; returns the task that takes back their false blocks when
    /// any were ever shown.
    pub(crate) fn reclaim(&self, gone: Vec<usize>) -> Option<IslandTask> {
        self.structures.reclaim(&gone);
        self.ghosts
            .load(Ordering::Relaxed)
            .then(|| -> IslandTask { Arc::new(move |r| ghosts::reclaim(r, &gone)) })
    }
}

fn no_blocks() -> Status {
    fail!(UNAVAILABLE, "this callback cannot reach the block services")
}

impl Call<'_, '_> {
    fn shared(&self) -> Result<Arc<Shared>, Status> {
        match (self.local, &self.access) {
            (Some(local), _) => Ok(local.session().blocks.clone()),
            (None, Access::Global(snapshot)) => snapshot
                .session
                .as_ref()
                .map(|session| session.blocks.clone())
                .ok_or_else(no_blocks),
            _ => Err(no_blocks()),
        }
    }
}

impl BlocksContext for Call<'_, '_> {
    fn block_entities_in(&mut self, area: abi::Area) -> Result<Vec<abi::BlockPos>, Status> {
        self.block_entities(area)
    }
    fn fill_blocks(
        &mut self,
        area: abi::Area,
        state: Handle,
        only: &[Handle],
        edit: u32,
    ) -> Result<u32, Status> {
        self.fill(area, state, only, edit)
    }
    fn write_area(&mut self, area: abi::Area, states: &[Handle], edit: u32) -> Result<u32, Status> {
        self.paste(area, states, edit)
    }
    fn write_blocks(
        &mut self,
        dim: Handle,
        cells: &[abi::BlockWrite],
        edit: u32,
    ) -> Result<u32, Status> {
        self.scatter(dim, cells, edit)
    }
    fn capture_structure(
        &mut self,
        plugin: usize,
        area: abi::Area,
        entities: bool,
    ) -> Result<Handle, Status> {
        self.capture(plugin, area, entities)
    }
    fn place_structure(
        &mut self,
        plugin: usize,
        structure: Handle,
        spec: abi::PlaceSpec,
        receipt: Option<Receipt>,
    ) -> Result<(), Status> {
        self.place(plugin, structure, &spec, receipt)
    }
    fn show_blocks(
        &mut self,
        plugin: usize,
        player: Handle,
        dim: Handle,
        cells: &[abi::BlockWrite],
    ) -> Result<(), Status> {
        self.show_ghosts(plugin, player, dim, cells)
    }
    fn particles_at(
        &mut self,
        dim: Handle,
        options: &str,
        points: &[abi::ParticlePoint],
        viewers: Option<&[Handle]>,
        force: bool,
    ) -> Result<(), Status> {
        self.particles_everywhere(dim, options, points, viewers, force)
    }
    fn sound_at(
        &mut self,
        at: abi::Location,
        sound: &str,
        source: u8,
        volume: f32,
        pitch: f32,
        viewers: Option<&[Handle]>,
    ) -> Result<(), Status> {
        self.sound_everywhere(at, sound, source, volume, pitch, viewers)
    }
    fn set_biome(&mut self, area: abi::Area, biome: u32) -> Result<u32, Status> {
        self.change_biome(area, biome)
    }
    fn read_chunk(
        &mut self,
        dim: Handle,
        x: i32,
        z: i32,
        flags: u32,
        reader: mc_bamboo_plugin::ChunkReader,
    ) -> Result<(), Status> {
        self.begin_read(dim, mc_bamboo_core::ChunkPos::new(x, z), flags, reader)
    }
    fn regenerate_chunk(
        &mut self,
        dim: Handle,
        x: i32,
        z: i32,
        receipt: Receipt,
    ) -> Result<(), Status> {
        self.begin_regenerate(dim, mc_bamboo_core::ChunkPos::new(x, z), receipt)
    }
    fn create_map(&mut self) -> Result<i32, Status> {
        self.new_map()
    }
    fn paint_map(&mut self, id: i32, at: MapRect, colors: &[u8]) -> Result<(), Status> {
        self.draw_map(id, at, colors)
    }
    fn send_map(
        &mut self,
        player: Handle,
        id: i32,
        at: MapRect,
        colors: &[u8],
    ) -> Result<(), Status> {
        self.show_map(player, id, at, colors)
    }
}

#[cfg(test)]
mod structure_tests;
#[cfg(test)]
pub(crate) mod tests;
