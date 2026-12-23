//! 放模板。[`Plan`] 是算好的一次放置；`PLACE_NOW` 当场跑完，不然由主控
//! （`world/plugin/placing.rs`）一块一块交给拥有它的岛，岛在 [`run`] 里按每刻的份额写。
//!
//! Placing structures. A [`Plan`] is one prepared placement. `PLACE_NOW` runs it on the spot;
//! otherwise the master (`world/plugin/placing.rs`) hands its chunks to the islands owning them,
//! which write their share for the tick in [`run`].
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use mc_bamboo_blocks::{
    archive::entity::read_entity_tree_with_data,
    entity::{EntityPersistentData, EntityRow},
};
use mc_bamboo_core::ChunkPos;
use mc_bamboo_data::{facts, state_facts};
use mc_bamboo_nbt::Tag;
use mc_bamboo_world::{
    chunk::bulk::{KEEP, cell_pos},
    palette::BLOCKS_PER_SECTION,
};
use mc_bamboo_worldgen::structure::{
    jigsaw::place::{hanging_facing, place_entities, relative_position, set_hanging_facing},
    template::{EntityEntry, StructureTemplate},
};

use super::{
    super::{entity_api::block_world, queries::columns, world_api::owns_chunk, *},
    Message, Shared,
    edit::{Sections, overlap, sections_of, set, update_flags},
    template::{Template, VOID, cell_nbt, roots_in, same_data, unpacked, within},
};

/// 一座岛一刻写多少，按 [`Meter`] 的单位；一格真改了算 1。
/// What one island writes per tick in [`Meter`] units, one per changed cell.
const SHARE: usize = 65_536;
/// 光照积压很多时只写这么多，等它追上来。 / The share while light lags far behind.
const LAGGING: usize = 4096;

/// 目标格换回模板里的位置。 / Turns a target offset back into a template position.
#[derive(Clone, Copy)]
struct Inverse {
    x: [i32; 2],
    z: [i32; 2],
}

impl Inverse {
    fn new(rotation: u8, mirror: u8) -> Self {
        let (mut x, mut z) = match rotation {
            1 => ([0, 1], [-1, 0]),
            2 => ([-1, 0], [0, -1]),
            3 => ([0, -1], [1, 0]),
            _ => ([1, 0], [0, 1]),
        };
        match mirror {
            1 => z = z.map(|v| -v),
            2 => x = x.map(|v| -v),
            _ => {}
        }
        Self { x, z }
    }
    fn apply(self, dx: i32, dz: i32) -> (i32, i32) {
        (
            self.x[0] * dx + self.x[1] * dz,
            self.z[0] * dx + self.z[1] * dz,
        )
    }
}

pub(crate) struct Plan {
    template: Arc<Template>,
    pub(crate) dim: DimId,
    pub(crate) at: BlockPos,
    rotation: u8,
    mirror: u8,
    edit: u32,
    flags: u32,
    inverse: Inverse,
    /// 真要写的一片，裁过以后的，不含上界。空的时候什么都不写。
    /// The box to write after clipping, exclusive above; empty when there is nothing to write.
    pub(crate) lo: BlockPos,
    pub(crate) hi: BlockPos,
    cells: HashMap<ChunkPos, Vec<(BlockPos, u32)>>,
    entities: HashMap<ChunkPos, Vec<u32>>,
    /// 每个实体这一次用的新 UUID，也用来认出「这是刚放下的，别清掉」。
    /// Each entity's fresh UUID for this placement, which also marks it as not to be cleared.
    uuids: Vec<uuid::Uuid>,
    fresh: HashSet<[u8; 16]>,
}

impl Plan {
    pub(super) fn new(template: Arc<Template>, spec: &abi::PlaceSpec) -> Result<Self, Status> {
        let dim = dimension(spec.dimension)?;
        let at = checked_pos(spec.at)?;
        let far = template.size.map(|axis| axis - 1);
        let turned = relative_position(
            (far[0], far[1], far[2]),
            spec.mirror.into(),
            spec.rotation.into(),
        );
        let end = [
            i64::from(at.x) + i64::from(turned.0),
            i64::from(at.y) + i64::from(turned.1),
            i64::from(at.z) + i64::from(turned.2),
        ];
        if end[0].abs() > 30_000_000 || end[2].abs() > 30_000_000 || end[1].abs() > 1 << 24 {
            return Err(fail!(
                INVALID,
                "the structure would reach outside the world"
            ));
        }
        let end = end.map(|v| v as i32);
        let mut lo = BlockPos::new(at.x.min(end[0]), at.y.min(end[1]), at.z.min(end[2]));
        let mut hi = BlockPos::new(
            at.x.max(end[0]) + 1,
            at.y.max(end[1]) + 1,
            at.z.max(end[2]) + 1,
        );
        if spec.flags & abi::PLACE_CLIP != 0 {
            let (min, max) = (spec.clip_min, spec.clip_max);
            lo = BlockPos::new(lo.x.max(min.x), lo.y.max(min.y), lo.z.max(min.z));
            hi = BlockPos::new(hi.x.min(max.x), hi.y.min(max.y), hi.z.min(max.z));
            if lo.x >= hi.x || lo.y >= hi.y || lo.z >= hi.z {
                (lo, hi) = (at, at);
            }
        }
        let landed = |[x, y, z]: [i32; 3]| {
            let (x, y, z) = relative_position((x, y, z), spec.mirror.into(), spec.rotation.into());
            at.offset(x, y, z)
        };
        let mut cells: HashMap<_, Vec<_>> = HashMap::new();
        for (index, cell) in template.cells.iter().enumerate() {
            let pos = landed(cell.at);
            if within(lo, hi, pos) {
                cells
                    .entry(pos.chunk())
                    .or_default()
                    .push((pos, index as u32));
            }
        }
        let mut entities: HashMap<_, Vec<_>> = HashMap::new();
        let mut uuids = Vec::new();
        if spec.flags & abi::PLACE_ENTITIES != 0 {
            for (index, entity) in template.entities.iter().enumerate() {
                uuids.push(uuid::Uuid::new_v4());
                let pos = landed(entity.cell);
                if within(lo, hi, pos) {
                    entities.entry(pos.chunk()).or_default().push(index as u32);
                }
            }
        }
        Ok(Self {
            dim,
            at,
            rotation: spec.rotation,
            mirror: spec.mirror,
            edit: spec.edit,
            flags: spec.flags,
            inverse: Inverse::new(spec.rotation, spec.mirror),
            lo,
            hi,
            cells,
            entities,
            fresh: uuids.iter().map(|uuid| *uuid.as_bytes()).collect(),
            uuids,
            template,
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.lo == self.hi
    }

    fn area(&self) -> abi::Area {
        abi::Area {
            dimension: self.dim.index() as u64,
            min: position(self.lo),
            max: position(self.hi),
        }
    }

    /// 这一块写完方块以后还有没有实体的事，那要等四周的方块也写好（画、展示框要靠着墙）。
    /// Whether a chunk has entity work left after its blocks, which waits for the blocks around it
    /// so that paintings and item frames have their wall.
    pub(crate) fn has_entity_step(&self, chunk: ChunkPos) -> bool {
        self.flags & abi::PLACE_CLEAR_ENTITIES != 0 || self.entities.contains_key(&chunk)
    }

    /// 写一段的方块，返回花了多少。 / Write the blocks of a section; returns its cost.
    fn section(&self, r: &mut Region, tools: &mut Tools, chunk: ChunkPos, y: i32) -> usize {
        let [xs, ys, zs] = overlap(self.lo, self.hi, chunk, y);
        let skip_air = self.flags & abi::PLACE_SKIP_AIR != 0;
        let air = |state: u32| state_facts(state) & facts::AIR != 0;
        let whole = xs.len() * ys.len() * zs.len() == BLOCKS_PER_SECTION;
        // 模板的段和世界的段对得齐时整段抄。 / Copy whole sections when the two grids line up.
        let base: [i32; 3] = {
            let offset = self.template.offset;
            [
                self.at.x - offset[0],
                self.at.y - offset[1],
                self.at.z - offset[2],
            ]
        };
        let aligned =
            self.rotation == 0 && self.mirror == 0 && base.iter().all(|corner| corner & 15 == 0);
        let mut cost = 32;
        if aligned && self.edit == abi::EDIT_QUIET && whole {
            let from = [chunk.x, y, chunk.z];
            let section = self
                .template
                .section([0, 1, 2].map(|i| from[i] - (base[i] >> 4)));
            let Some(section) = section else { return cost };
            if !section.may_have(|state| state == VOID || skip_air && air(state)) {
                return cost + tools.sections.write_whole(r, chunk, y, section) as usize;
            }
        }
        cost += 600;
        let corner = BlockPos::new(chunk.x << 4, y << 4, chunk.z << 4);
        let cells = &mut tools.sections.cells;
        cells.fill(KEEP);
        let mut last = (VOID, KEEP);
        let mut any = false;
        for dy in ys {
            for dz in zs.clone() {
                for dx in xs.clone() {
                    let to = corner.offset(dx as i32, dy as i32, dz as i32);
                    let (x, z) = self.inverse.apply(to.x - self.at.x, to.z - self.at.z);
                    let state = tools.source.get(&self.template, [x, to.y - self.at.y, z]);
                    if state != last.0 {
                        let new = if state == VOID || skip_air && air(state) {
                            KEEP
                        } else {
                            self.turn(state)
                        };
                        last = (state, new);
                    }
                    cells[dy << 8 | dz << 4 | dx] = last.1;
                    any |= last.1 != KEEP;
                }
            }
        }
        if !any {
            return cost;
        }
        if self.edit == abi::EDIT_QUIET {
            return cost + tools.sections.write_cells(r, chunk, y) as usize;
        }
        let flags = update_flags(self.edit);
        let written = block_world(r, |world| {
            let cells = cells.iter().enumerate();
            cells
                .filter(|&(_, &state)| state != KEEP)
                .filter(|&(cell, &state)| set(world, cell_pos(corner, cell as u16), state, flags))
                .count()
        });
        cost + written * 8
    }

    fn turn(&self, state: u32) -> u32 {
        let state = mc_bamboo_data::state_mirror(state, self.mirror.into());
        mc_bamboo_data::state_rotation(state, self.rotation.into())
    }

    /// 这一段里带数据的格子：和现在的不一样才写。 / Cells with data in a section, written only if different.
    fn contents(&self, r: &mut Region, chunk: ChunkPos, y: i32) -> usize {
        let Some(cells) = self.cells.get(&chunk) else {
            return 0;
        };
        let mut cost = 0;
        for &(pos, index) in cells.iter().filter(|(pos, _)| pos.y >> 4 == y) {
            let nbt = &self.template.cells[index as usize].nbt;
            cost += 64;
            if cell_nbt(r, pos).is_none_or(|now| same_data(&now, nbt)) {
                continue;
            }
            let Some(entries) = unpacked(nbt) else {
                continue;
            };
            let tag = Tag::Compound(entries);
            let cell = crate::region::block_entity_cell::write(r, pos, &tag);
            if let Err(error) = cell {
                tracing::debug!(
                    ?pos,
                    ?error,
                    "a structure's block entity could not be placed"
                );
            } else if self.edit & abi::EDIT_NEIGHBORS != 0 {
                crate::region::block_entity_cell::set_changed(r, pos);
            }
        }
        cost
    }

    /// 清掉这一块里原有的实体，这一次刚放下的除外。
    /// Clear the entities that were in this chunk, sparing those this placement added.
    fn clear(&self, r: &mut Region, chunk: ChunkPos) -> usize {
        if self.flags & abi::PLACE_CLEAR_ENTITIES == 0 {
            return 0;
        }
        let (x, z) = (chunk.x << 4, chunk.z << 4);
        let lo = BlockPos::new(self.lo.x.max(x), self.lo.y, self.lo.z.max(z));
        let hi = BlockPos::new(self.hi.x.min(x + 16), self.hi.y, self.hi.z.min(z + 16));
        let mut gone = roots_in(r, self.area(), lo, hi);
        gone.retain(|&uid| {
            r.entities
                .public_at(uid)
                .is_some_and(|public| !self.fresh.contains(&public.uuid))
        });
        let mut next = 0;
        while let Some(&uid) = gone.get(next) {
            next += 1;
            // 骑着它的也走；玩家不在实体表里，只会下来。
            // Riders go too; players are not in the entity table and merely dismount.
            if let Some(public) = r.entities.public_at(uid) {
                gone.extend(
                    public
                        .passengers
                        .iter()
                        .filter(|&&rider| r.entities.public_at(rider).is_some()),
                );
            }
        }
        if gone.is_empty() {
            return 0;
        }
        for &uid in &gone {
            if let Some(public) = r.entities.public_at(uid) {
                r.dirty.mark_entities(public.chunk_position());
            }
        }
        block_world(r, |world| {
            for &uid in gone.iter().rev() {
                world.remove_entity(uid);
            }
        });
        gone.len() * 64
    }

    /// 放下这一块里的实体。 / Add the entities of this chunk.
    fn spawn(&self, r: &mut Region, chunk: ChunkPos) -> usize {
        let Some(list) = self.entities.get(&chunk) else {
            return 0;
        };
        for &index in list {
            let entity = &self.template.entities[index as usize];
            let Some(entries) = unpacked(&entity.nbt) else {
                continue;
            };
            if let Some((rows, data)) = self.entity_rows(entity.at, entity.cell, entries, index)
                && let Some(root) = rows.first()
            {
                let home = root.public.chunk_position();
                if r.chunks.is_loaded(home) {
                    r.entities.insert_template_tree_with_data(rows, data);
                    r.dirty.mark_entities(home);
                }
            }
        }
        list.len() * 128
    }

    fn entity_rows(
        &self,
        at: [f64; 3],
        cell: [i32; 3],
        entries: Vec<(String, Tag)>,
        index: u32,
    ) -> Option<(Vec<EntityRow>, EntityPersistentData)> {
        let (old, facing) = (place_of(&entries), hanging_facing(&entries));
        let even = painting_width(&entries).is_some_and(|width| width % 2 == 0);
        // 位置和朝向交给官方那一份算法，只装这一个实体。
        // The vanilla algorithm works out position and rotation for a structure of this one entity.
        let one = StructureTemplate {
            entities: vec![EntityEntry {
                pos: (at[0], at[1], at[2]),
                block_pos: (cell[0], cell[1], cell[2]),
                nbt: Tag::Compound(entries),
            }],
            ..StructureTemplate::empty()
        };
        let placed = place_entities(
            &one,
            (self.at.x, self.at.y, self.at.z),
            self.mirror.into(),
            self.rotation.into(),
            None,
        )
        .pop()?;
        let Tag::Compound(mut fields) = placed.tag else {
            return None;
        };
        let new = [placed.x, placed.y, placed.z];
        put(
            &mut fields,
            "Rotation",
            Tag::List(vec![Tag::Float(placed.y_rot), Tag::Float(placed.x_rot)]),
        );
        put(&mut fields, "UUID", uuid_tag(self.uuids[index as usize]));
        if let Some(facing) = facing {
            self.hang(&mut fields, facing, cell, even);
        }
        self.settle(&mut fields, old.unwrap_or(new), new, 0);
        let mut data = EntityPersistentData::new();
        let rows = read_entity_tree_with_data(&Tag::Compound(fields), &mut 0, &mut data);
        Some((rows.ok()??, data))
    }

    /// 骑着的跟到新位置、换新 UUID；拴在栅栏上的绳子也跟着挪。
    /// Move riders along with fresh UUIDs, and the fence a leash is tied to.
    fn settle(&self, fields: &mut [(String, Tag)], old: [f64; 3], new: [f64; 3], depth: usize) {
        for (key, value) in fields.iter_mut() {
            match (key.as_str(), value) {
                ("leash", Tag::IntArray(knot)) if knot.len() == 3 => {
                    let cell = |at: [f64; 3]| at.map(|v| v.floor() as i32);
                    let (from, to) = (cell(old), cell(new));
                    let away = |i: usize| knot[i].saturating_sub(from[i]);
                    let turned = relative_position(
                        (away(0), away(1), away(2)),
                        self.mirror.into(),
                        self.rotation.into(),
                    );
                    knot.copy_from_slice(&[
                        to[0].saturating_add(turned.0),
                        to[1].saturating_add(turned.1),
                        to[2].saturating_add(turned.2),
                    ]);
                }
                ("Passengers", Tag::List(riders)) if depth < 64 => {
                    for rider in riders {
                        let Tag::Compound(rider) = rider else {
                            continue;
                        };
                        let was = place_of(rider).unwrap_or(old);
                        let at = [new[0], new[1] + (was[1] - old[1]), new[2]];
                        put(rider, "Pos", Tag::List(at.map(Tag::Double).to_vec()));
                        put(rider, "UUID", uuid_tag(uuid::Uuid::new_v4()));
                        self.settle(rider, was, at, depth + 1);
                    }
                }
                _ => {}
            }
        }
    }

    /// 展示框和画跟着墙走：朝向和方块一样先镜像再转，挂的那一格也跟着。官方 `/place template`
    /// 先转后镜像，又转又镜像时会从墙上掉下来，边长是偶数的画还会挪一格，这里不学。
    ///
    /// Item frames and paintings follow their wall: mirrored before turned like blocks, with their
    /// cell along. Vanilla `/place template` turns first, so a quarter turn with a mirror takes them
    /// off the wall, and shifts even-sided paintings by one; neither is copied here.
    fn hang(
        &self,
        fields: &mut Vec<(String, Tag)>,
        facing: Option<u32>,
        cell: [i32; 3],
        even: bool,
    ) {
        let (mirror, rotation) = (u32::from(self.mirror), u32::from(self.rotation));
        let mut cell = (cell[0], cell[1], cell[2]);
        if let Some(side) = facing {
            let flips = [2, 0, 1][mirror as usize];
            let turned = if side % 2 == flips { side ^ 2 } else { side };
            set_hanging_facing(fields, (turned + rotation) & 3);
            if even && mirror != 0 {
                // 偶数宽的画从挂的那格往逆时针一侧多占半边，镜像以后要从另一头数起。
                // An even width reaches further on the counter-clockwise side of its cell, so the
                // mirrored painting counts from the other end.
                let (dx, dz) = [(1, 0), (0, 1), (-1, 0), (0, -1)][side as usize];
                cell = (cell.0 + dx, cell.1, cell.2 + dz);
            }
        }
        let (x, y, z) = relative_position(cell, mirror, rotation);
        let at = [self.at.x + x, self.at.y + y, self.at.z + z];
        put(fields, "block_pos", Tag::IntArray(at.to_vec()));
    }

    /// 一块的方块，从 `from` 那一段起。份额用完时停在下一段，返回那一段；全写完返回 `None`。
    /// A chunk's blocks from section `from`. Stops at the next section once the share is used up and
    /// returns it, or `None` when the chunk is finished.
    fn blocks(
        &self,
        r: &mut Region,
        tools: &mut Tools,
        meter: &mut Meter,
        chunk: ChunkPos,
        from: Option<i32>,
    ) -> Option<i32> {
        let sections = sections_of(r, self.lo, self.hi);
        if from.is_none() {
            meter.spend(self.clear(r, chunk));
        }
        for y in from.unwrap_or(*sections.start())..=*sections.end() {
            if meter.is_empty() {
                return Some(y);
            }
            let cost = self.section(r, tools, chunk, y) + self.contents(r, chunk, y);
            meter.spend(cost);
        }
        if self.edit == abi::EDIT_QUIET {
            // 模板不带计划刻；原来排着的留着会让刚放好的水、沙子接着动。
            // Structures carry no scheduled ticks, and old ones would set placed water and sand moving.
            meter.spend(r.block_ticks.scheduled_len() / 8);
            let ticks = r
                .block_ticks
                .clear(|pos| pos.chunk() == chunk && within(self.lo, self.hi, pos));
            if ticks != 0 {
                r.dirty.mark(chunk);
            }
        }
        None
    }

    fn finish(&self, r: &mut Region, meter: &mut Meter, chunk: ChunkPos) {
        meter.spend(self.clear(r, chunk) + self.spawn(r, chunk));
    }

    /// 当场做完。区块要都在手里。 / Do it all now; every chunk must be owned.
    pub(super) fn run_now(&self, r: &mut Region) {
        if self.is_empty() {
            return;
        }
        let (mut tools, mut meter) = (Tools::default(), Meter(usize::MAX));
        for chunk in columns(self.area()) {
            self.blocks(r, &mut tools, &mut meter, chunk, None);
        }
        for chunk in columns(self.area()) {
            self.finish(r, &mut meter, chunk);
        }
    }
}

/// 画有几格宽，不是画时没有。 / How many cells wide a painting is; `None` for anything else.
fn painting_width(fields: &[(String, Tag)]) -> Option<i32> {
    let text = |name: &str| match &fields.iter().find(|(key, _)| key == name)?.1 {
        Tag::String(text) => Some(text.as_str()),
        _ => None,
    };
    if text("id")? != "minecraft:painting" {
        return None;
    }
    let variant = text("variant").and_then(mc_bamboo_data::painting::id_of);
    let variant = variant.unwrap_or(mc_bamboo_data::painting::DEFAULT_VARIANT);
    Some(mc_bamboo_data::painting::size(variant)?.0)
}

fn place_of(fields: &[(String, Tag)]) -> Option<[f64; 3]> {
    let at = fields.iter().find(|(key, _)| key == "Pos");
    match &at?.1 {
        Tag::List(list) => match list[..] {
            [Tag::Double(x), Tag::Double(y), Tag::Double(z)] => Some([x, y, z]),
            _ => None,
        },
        _ => None,
    }
}

fn put(fields: &mut Vec<(String, Tag)>, key: &str, value: Tag) {
    fields.retain(|(name, _)| name != key);
    fields.push((key.to_owned(), value));
}

fn uuid_tag(uuid: uuid::Uuid) -> Tag {
    let bits = uuid.as_u128();
    Tag::IntArray([96, 64, 32, 0].map(|shift| (bits >> shift) as i32).to_vec())
}

/// 这一刻还能写多少。 / What may still be written this tick.
struct Meter(usize);
impl Meter {
    fn spend(&mut self, cost: usize) {
        self.0 = self.0.saturating_sub(cost);
    }
    fn is_empty(&self) -> bool {
        self.0 == 0
    }
}

#[derive(Default)]
struct Tools {
    sections: Sections,
    source: Source,
}

/// 从模板里逐格取。一段目标最多跨八段模板，都展开着放。
/// Reads single cells of a template. One target section meets at most eight template sections,
/// which are kept unpacked.
#[derive(Default)]
struct Source {
    slots: [Slot; 8],
}
#[derive(Default)]
struct Slot {
    of: Option<(*const Template, [i32; 3])>,
    cells: Option<Box<[u32; BLOCKS_PER_SECTION]>>,
}

impl Source {
    fn get(&mut self, template: &Template, at: [i32; 3]) -> u32 {
        let at: [i32; 3] = std::array::from_fn(|i| at[i] + template.offset[i]);
        let section = at.map(|v| v >> 4);
        let slot = (section[0] & 1) | (section[1] & 1) << 1 | (section[2] & 1) << 2;
        let slot = &mut self.slots[slot as usize];
        let of = Some((std::ptr::from_ref(template), section));
        let cells = slot
            .cells
            .get_or_insert_with(|| Box::new([VOID; BLOCKS_PER_SECTION]));
        if slot.of != of {
            slot.of = of;
            match template.section(section) {
                Some(found) => found.unpack(cells),
                None => cells.fill(VOID),
            }
        }
        cells[((at[1] & 15) << 8 | (at[2] & 15) << 4 | at[0] & 15) as usize]
    }
}

/// 一块做到哪一步。 / How far a chunk has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// 写方块，从这一段起，`None` 是还没动过。 / Blocks from this section, `None` when untouched.
    Blocks(Option<i32>),
    Entities,
    Done,
}

/// 主控交给一座岛的一块。 / One chunk handed to an island by the master.
pub(crate) struct Work {
    pub job: u64,
    pub plan: Arc<Plan>,
    pub chunk: ChunkPos,
    pub step: Step,
    /// 全写完了，要叫的 `done`。 / The `done` to call once everything is written.
    pub done: Option<mc_bamboo_plugin::Scheduled>,
}

/// 做主控交来的活。活一定在这一刻还回去，做没做完都写明做到哪一步。
/// Do the work the master handed over. All of it goes back this tick with the step it reached.
pub(crate) fn run(r: &mut Region) {
    let Some(local) = &mut r.plugins else { return };
    if local.placing.is_empty() {
        return;
    }
    let work = std::mem::take(&mut local.placing);
    let shared: Arc<Shared> = local.session.blocks.clone();
    let share = if r.chunks.has_large_light_backlog() {
        LAGGING
    } else {
        SHARE
    };
    let (mut tools, mut meter) = (Tools::default(), Meter(share));
    for Work {
        job,
        plan,
        chunk,
        mut step,
        done,
    } in work
    {
        if let Some(task) = done {
            let here = owns_chunk(r, chunk, true);
            if let Some(local) = r.plugins.as_mut().filter(|_| here) {
                local.due.push((task, 0));
            }
            let step = if here { Step::Done } else { Step::Entities };
            shared.push(Message::Report { job, chunk, step });
            continue;
        }
        if !meter.is_empty() && owns_chunk(r, chunk, true) {
            step = match step {
                Step::Blocks(from) => {
                    let next = plan.blocks(r, &mut tools, &mut meter, chunk, from);
                    match next {
                        Some(y) => Step::Blocks(Some(y)),
                        None if plan.has_entity_step(chunk) => Step::Entities,
                        None => Step::Done,
                    }
                }
                Step::Entities => {
                    plan.finish(r, &mut meter, chunk);
                    Step::Done
                }
                Step::Done => step,
            };
        }
        shared.push(Message::Report { job, chunk, step });
    }
}

impl Call<'_, '_> {
    pub(super) fn capture(
        &mut self,
        plugin: usize,
        area: abi::Area,
        entities: bool,
    ) -> Result<Handle, Status> {
        let template = Template::capture(self.owned_area(area)?, area, entities)?;
        self.shared()?.structures.insert(plugin, template)
    }

    pub(super) fn place(
        &mut self,
        plugin: usize,
        structure: Handle,
        spec: &abi::PlaceSpec,
        receipt: Option<mc_bamboo_plugin::Receipt>,
    ) -> Result<(), Status> {
        let shared = self.shared()?;
        let plan = Plan::new(shared.structures.get(plugin, structure)?, spec)?;
        let Some(receipt) = receipt else {
            let r = if plan.is_empty() {
                self.dimension_region(spec.dimension)?
            } else {
                self.owned_area(plan.area())?
            };
            plan.run_now(r);
            return Ok(());
        };
        shared.request(plan, receipt)
    }
}
