//! 在后台读区块、丢掉区块（1.4）。
//!
//! 岛上只抄一份（[`Copied`]），打包成插件看的样子（[`Packed`]）和回调都在插件的区块线程上。区块
//! 不在手里时交给主控，那一半在 `world/plugin/chunks.rs`。
//!
//! Reading chunks in the background and discarding them (1.4).
//!
//! The island only takes a copy ([`Copied`]); packing it the way plugins see it ([`Packed`]) and
//! the callback happen on the plugins' chunk threads. What is not at hand goes to the master,
//! whose half is in `world/plugin/chunks.rs`.
use super::{Access, Call, Session, Status};
use crate::{
    command_block::CommandBlockData,
    container::ContainerEntry,
    global_port::GlobalEffect,
    lectern::Book,
    region::{
        Region, RegionColumn, block_entity_cell,
        chunk_content::{BlockEntityParts, EncodeParts},
    },
};
use mc_bamboo_blocks::ChunkRedstone;
use mc_bamboo_core::{BlockPos, ChunkPos, DimId};
use mc_bamboo_data::registries::block_entity_type as kinds;
use mc_bamboo_nbt::Tag;
use mc_bamboo_plugin::{
    ChunkReader, Receipt,
    abi::{self, Handle},
    fail,
};
use mc_bamboo_protocol::components::ComponentPatch;
use mc_bamboo_world::{
    chunk::{Chunk, HeightmapKind},
    palette::{PaletteView, PalettedContainer, disk_bits, pack_values},
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

/// 一个插件同时最多有几块在读。 / Chunks one plugin may be reading at once.
pub(crate) const READING: u32 = 256;

/// 没在手里、要主控去找的一块。 / A chunk not at hand, for the master to find.
pub(crate) struct Read {
    pub(crate) dim: DimId,
    pub(crate) pos: ChunkPos,
    /// `READ_*`
    pub(crate) flags: u32,
    pub(crate) reading: Reading,
}

pub(crate) struct Regenerate {
    pub(crate) dim: DimId,
    pub(crate) pos: ChunkPos,
    pub(crate) receipt: Receipt,
}

/// 各插件在读几块。 / How many chunks each plugin is reading.
#[derive(Default)]
pub(crate) struct Reads(Box<[AtomicU32]>);

impl Reads {
    pub(crate) fn new(plugins: usize) -> Self {
        Self((0..plugins).map(|_| AtomicU32::new(0)).collect())
    }

    #[cfg(test)]
    pub(crate) fn of(&self, plugin: usize) -> u32 {
        self.0[plugin].load(Ordering::SeqCst)
    }
}

/// 欠插件的一次回调。丢掉不交是停用或关服了，名额照样还。
/// A callback owed to a plugin. Dropped unanswered when it is disabled or the server stops; the
/// place is given back all the same.
pub(crate) struct Reading {
    session: Arc<Session>,
    reader: Option<ChunkReader>,
}

impl Reading {
    fn begin(session: &Arc<Session>, reader: ChunkReader) -> Result<Self, Status> {
        let count = &session.reads.0[reader.plugin()];
        if count.fetch_add(1, Ordering::SeqCst) >= READING {
            count.fetch_sub(1, Ordering::SeqCst);
            return Err(fail!(
                REFUSED,
                "this plugin is already reading {READING} chunks"
            ));
        }
        Ok(Self {
            session: session.clone(),
            reader: Some(reader),
        })
    }

    pub(crate) fn plugin(&self) -> usize {
        self.reader.expect("还没交").plugin()
    }

    /// 在插件的区块线程上接着做。关服时 `work` 连着自己一起丢掉。
    /// Carry on on the plugins' chunk threads; `work` is dropped, itself included, on shutdown.
    pub(crate) fn hand_over(self, work: impl FnOnce(Self) + Send + 'static) {
        let session = self.session.clone();
        let world = mc_bamboo_data::world_data::carry();
        let _ = session.hooks.submit_chunk_work(self.plugin(), move || {
            let _bound = world.bind();
            work(self);
        });
    }

    /// 交给插件，恰好一次。在区块线程上调。 / Answer the plugin, exactly once, on a chunk thread.
    pub(crate) fn answer(mut self, copied: Option<Packed>) {
        let reader = self.reader.take().expect("还没交");
        let count = &self.session.reads.0[reader.plugin()];
        // 回调里就能接着读下一块。 / The callback may already ask for the next chunk.
        count.fetch_sub(1, Ordering::SeqCst);
        let hooks = &self.session.hooks;
        match copied {
            Some(copied) => copied.show(|view| unsafe { hooks.chunk_view(reader, Some(view)) }),
            None => unsafe { hooks.chunk_view(reader, None) },
        }
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        if let Some(reader) = self.reader.take() {
            self.session.reads.0[reader.plugin()].fetch_sub(1, Ordering::SeqCst);
            self.session.hooks.forget_reader(reader);
        }
    }
}

/// 一格方块实体不在 [`Chunk`] 里的那些。 / What a block entity keeps outside its [`Chunk`].
struct Extra {
    live: Option<Result<Vec<(String, Tag)>, String>>,
    container: Option<ContainerEntry>,
    item: Option<ComponentPatch>,
    command: Option<CommandBlockData>,
    book: Option<Book>,
}

/// 某一刻的一块，方块照原样抄，还没打包。
/// A chunk as it was at one moment, its blocks cloned as they are and not packed yet.
pub(crate) struct Copied {
    pos: ChunkPos,
    chunk: Chunk,
    redstone: ChunkRedstone,
    extras: BTreeMap<BlockPos, Extra>,
    entities: u32,
}

impl BlockEntityParts for Copied {
    fn chunk(&self) -> &Chunk {
        &self.chunk
    }
    fn live_additional(&self, pos: BlockPos) -> Option<Result<Vec<(String, Tag)>, String>> {
        self.extras.get(&pos)?.live.clone()
    }
    fn redstone(&self) -> &ChunkRedstone {
        &self.redstone
    }
    fn container(&self, pos: BlockPos) -> Option<&ContainerEntry> {
        self.extras.get(&pos)?.container.as_ref()
    }
    fn block_item(&self, pos: BlockPos) -> Option<&ComponentPatch> {
        self.extras.get(&pos)?.item.as_ref()
    }
    fn command_block(&self, pos: BlockPos) -> Option<&CommandBlockData> {
        self.extras.get(&pos)?.command.as_ref()
    }
    fn book(&self, pos: BlockPos) -> Option<&Book> {
        self.extras.get(&pos)?.book.as_ref()
    }
}

/// 这一块里的方块实体的世界坐标和种类。 / World positions and types of a chunk's block entities.
fn block_entities(chunk: &Chunk, pos: ChunkPos) -> impl Iterator<Item = (BlockPos, i32)> + '_ {
    chunk.block_entities().map(move |entity| {
        let (x, z) = (pos.x * 16 + entity.x as i32, pos.z * 16 + entity.z as i32);
        (BlockPos::new(x, entity.y, z), entity.kind)
    })
}

impl Copied {
    /// 岛上加载着的一块。 / A chunk loaded on an island.
    pub(crate) fn from_region(region: &Region, pos: ChunkPos) -> Option<Self> {
        if !region.chunks.is_loaded(pos) {
            return None;
        }
        let chunk = region.chunks.chunk(pos);
        let extra = |at: BlockPos| Extra {
            live: region.block_entities.find_dyn(at).map(|live| {
                mc_bamboo_blocks::archive::write_block_entity_additional(live)
                    .map_err(|error| error.0)
            }),
            container: region.containers.get(&at).cloned(),
            item: region.block_items.get(&at).cloned(),
            command: region.command_blocks.get(&at).cloned(),
            book: region.lecterns.books.get(&at).cloned(),
        };
        Some(Self {
            pos,
            extras: block_entities(chunk, pos)
                .map(|(at, _)| (at, extra(at)))
                .collect(),
            chunk: chunk.clone(),
            redstone: region
                .redstone
                .snapshot_chunk(pos, region.block_ticks.now()),
            entities: region.entities.chunk_members(pos).count() as u32,
        })
    }

    /// 停放着、还没写完盘的一块。 / A chunk parked until its write lands.
    pub(crate) fn from_column(column: &RegionColumn, pos: ChunkPos) -> Self {
        let chunk = column.chunk_column().chunk();
        let extra = |at: BlockPos| Extra {
            live: EncodeParts::live_additional(column, at),
            container: EncodeParts::container(column, at).cloned(),
            item: EncodeParts::block_item(column, at).cloned(),
            command: EncodeParts::command_block(column, at).cloned(),
            book: EncodeParts::book(column, at).cloned(),
        };
        Self {
            pos,
            extras: block_entities(chunk, pos)
                .map(|(at, _)| (at, extra(at)))
                .collect(),
            chunk: chunk.clone(),
            redstone: EncodeParts::redstone(column).clone(),
            entities: column.entities().rows().len() as u32,
        }
    }

    /// 抄它花了多少，一个方块实体算一份，约 0.15 µs。
    /// What copying it took, in block entities of about 0.15 µs each.
    pub(crate) fn cost(&self) -> usize {
        100 + self.extras.len()
    }

    pub(crate) fn pack(self) -> Packed {
        Packed::new(&self, self.pos, self.entities)
    }
}

#[cfg_attr(test, derive(PartialEq))]
struct Section {
    palette: Vec<Handle>,
    bits: u32,
    data: Vec<u64>,
}

impl Section {
    fn new(blocks: &PalettedContainer) -> Self {
        let handles = |ids: &[u32]| ids.iter().map(|&id| id.into()).collect();
        match blocks.palette() {
            PaletteView::Single(state) => Self {
                palette: vec![state.into()],
                bits: 0,
                data: Vec::new(),
            },
            PaletteView::Indirect(ids) => Self {
                palette: handles(ids),
                bits: blocks.bits().into(),
                data: blocks.data().to_vec(),
            },
            // 直接存全局编号的段，照用到的状态现建一张表。
            // A section holding global ids directly gets a palette of the states it uses.
            PaletteView::Global => {
                let mut cells = [0; 4096];
                blocks.unpack(&mut cells);
                let mut states = cells.to_vec();
                states.sort_unstable();
                states.dedup();
                let index = |state| states.binary_search(state).expect("刚收的") as u32;
                let bits = disk_bits(states.len(), false);
                Self {
                    data: pack_values(cells.each_ref().map(index).into_iter(), bits),
                    bits: bits.into(),
                    palette: handles(&states),
                }
            }
        }
    }
}

/// 打包好的一块，只差指针。 / A packed chunk, wanting only the pointers.
#[cfg_attr(test, derive(PartialEq))]
pub(crate) struct Packed {
    pos: ChunkPos,
    min_section: i32,
    sections: Vec<Section>,
    heightmaps: Vec<i32>,
    block_entities: Vec<(BlockPos, i32, Vec<u8>)>,
    entities: u32,
}

impl Packed {
    /// 盘上读来或生成的一块。 / A chunk read from disk or generated.
    pub(crate) fn of_column(column: &RegionColumn, pos: ChunkPos) -> Self {
        Self::new(column, pos, column.entities().rows().len() as u32)
    }

    fn new(parts: &impl BlockEntityParts, pos: ChunkPos, entities: u32) -> Self {
        let chunk = parts.chunk();
        let columns = || (0..16).flat_map(|z| (0..16).map(move |x| (x, z)));
        let heights = HeightmapKind::ALL.into_iter();
        let nbt = |(at, kind): (BlockPos, i32)| {
            let tag = block_entity_cell::read_parts(parts, at, kinds::name_of(kind)?).ok()?;
            let mut bytes = Vec::new();
            tag.write_network(&mut bytes);
            Some((at, kind, bytes))
        };
        Self {
            pos,
            min_section: chunk.height().min_y() >> 4,
            sections: chunk
                .sections()
                .iter()
                .map(|section| Section::new(section.blocks()))
                .collect(),
            heightmaps: heights
                .flat_map(|kind| columns().map(move |(x, z)| chunk.heightmap_y(kind, x, z)))
                .collect(),
            block_entities: block_entities(chunk, pos).filter_map(nbt).collect(),
            entities,
        }
    }

    /// 视图只在 `look` 里有效。 / The view is valid inside `look` only.
    fn show(&self, look: impl FnOnce(&abi::ChunkView)) {
        let sections: Vec<abi::SectionView> = self
            .sections
            .iter()
            .map(|section| abi::SectionView {
                palette: section.palette.as_ptr(),
                palette_count: section.palette.len() as u32,
                bits: section.bits,
                data: section.data.as_ptr(),
                data_count: section.data.len() as u32,
                reserved: 0,
            })
            .collect();
        let block_entities: Vec<abi::BlockEntityView> = self
            .block_entities
            .iter()
            .map(|(at, kind, nbt)| abi::BlockEntityView {
                pos: super::position(*at),
                kind: *kind,
                nbt: abi::Bytes::borrowed(nbt),
            })
            .collect();
        look(&abi::ChunkView {
            size: size_of::<abi::ChunkView>() as u32,
            x: self.pos.x,
            z: self.pos.z,
            min_section: self.min_section,
            sections: sections.as_ptr(),
            section_count: sections.len() as u32,
            block_entity_count: block_entities.len() as u32,
            heightmaps: self.heightmaps.as_ptr(),
            block_entities: block_entities.as_ptr(),
            entity_count: self.entities,
            reserved: 0,
        });
    }
}

impl Call<'_, '_> {
    pub(super) fn begin_read(
        &mut self,
        dim: Handle,
        pos: ChunkPos,
        flags: u32,
        reader: ChunkReader,
    ) -> Result<(), Status> {
        let dim = super::regions::known(dim)?;
        let reading = Reading::begin(&self.session()?.clone(), reader)?;
        // 就在手里的当场抄：之后这一刻再怎么改都和这份副本无关。
        // What is at hand is copied on the spot; later changes in this tick do not reach the copy.
        let region = match &mut self.access {
            Access::World(world) => world.region_mut(dim).map(|region| &*region),
            Access::Island(region) if region.dim == dim => Some(&**region),
            _ => None,
        };
        if let Some(copied) = region.and_then(|region| Copied::from_region(region, pos)) {
            reading.hand_over(|reading| reading.answer(Some(copied.pack())));
            return Ok(());
        }
        let read = Read {
            dim,
            pos,
            flags,
            reading,
        };
        self.effects
            .push(GlobalEffect::PluginRegion(super::regions::Request::Read(
                read,
            )));
        Ok(())
    }

    pub(super) fn begin_regenerate(
        &mut self,
        dim: Handle,
        pos: ChunkPos,
        receipt: Receipt,
    ) -> Result<(), Status> {
        let dim = super::regions::known(dim)?;
        let work = Regenerate { dim, pos, receipt };
        self.effects.push(GlobalEffect::PluginRegion(
            super::regions::Request::Discard(work),
        ));
        Ok(())
    }
}
