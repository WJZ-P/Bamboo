//! 只在插件请求时构建查询结果。 / Materialize views only on demand.
use super::*;
use mc_bamboo_core::ChunkPos;
use mc_bamboo_worldgen::feature::state::with_property;

pub(super) fn parse(input: &str) -> Result<Handle, Status> {
    let (name, properties) = match input.split_once('[') {
        Some((name, tail)) => (
            name,
            Some(
                tail.strip_suffix(']')
                    .ok_or_else(|| fail!(INVALID, "{input:?} has no closing bracket"))?,
            ),
        ),
        None => (input, None),
    };
    if name.is_empty() || name.contains(['{', '}', ']']) {
        return Err(fail!(
            INVALID,
            "{input:?} is not a block state such as minecraft:oak_log[axis=x]"
        ));
    }
    let block = mc_bamboo_data::block_by_name(name)
        .ok_or_else(|| fail!(NOT_FOUND, "there is no block {name}"))?;
    let mut state = block.default_state;
    if let Some(properties) = properties {
        let mut seen = std::collections::BTreeSet::new();
        for pair in properties.split(',') {
            let (key, value) = pair
                .split_once('=')
                .ok_or_else(|| fail!(INVALID, "{pair:?} is not property=value"))?;
            if !seen.insert(key) {
                return Err(fail!(INVALID, "{key} is given twice"));
            }
            state = with_property(state, key, value)
                .ok_or_else(|| fail!(INVALID, "{name} has no property {key}={value}"))?;
        }
    }
    Ok(state.into())
}

pub(super) fn format(state: Handle) -> Result<String, Status> {
    use std::fmt::Write;
    let state = u32::try_from(state).map_err(|_| Status::NOT_FOUND)?;
    let block = mc_bamboo_data::block_of_state(state).ok_or(Status::NOT_FOUND)?;
    let mut out = block.name.to_owned();
    if !block.properties.is_empty() {
        let mut index = (state - block.first_state) as usize;
        let mut values = Vec::with_capacity(block.properties.len());
        for property in block.properties.iter().rev() {
            values.push(property.values[index % property.values.len()]);
            index /= property.values.len();
        }
        out.push('[');
        for (p, value) in block.properties.iter().zip(values.into_iter().rev()) {
            if !out.ends_with('[') {
                out.push(',');
            }
            let _ = write!(out, "{}={}", p.name, value);
        }
        out.push(']');
    }
    Ok(out)
}

// The ABI checks the bounds and the 16-column limit before dispatch.
fn columns(area: abi::Area) -> impl Iterator<Item = ChunkPos> {
    let (lo, hi) = (area.min, area.max);
    ((lo.x >> 4)..=((hi.x - 1) >> 4))
        .flat_map(move |x| ((lo.z >> 4)..=((hi.z - 1) >> 4)).map(move |z| ChunkPos::new(x, z)))
}

fn inside(area: abi::Area, at: mc_bamboo_core::Vec3) -> bool {
    let (lo, hi) = (area.min, area.max);
    let contains = |a: i32, b: i32, v: f64| f64::from(a) <= v && v < f64::from(b);
    contains(lo.x, hi.x, at.x) && contains(lo.y, hi.y, at.y) && contains(lo.z, hi.z, at.z)
}

impl Call<'_, '_> {
    /// 按列、按段抄，每列只查一次归属和加载。 / Copies by column and section, checking ownership
    /// and loading once per column.
    pub(super) fn copy_area(
        &self,
        area: abi::Area,
        out: &mut [std::mem::MaybeUninit<Handle>],
    ) -> Result<(), Status> {
        let (lo, hi) = (area.min, area.max);
        let (region, whole) = match &self.access {
            Access::Island(r) => (
                (r.dim.index() as u64 == area.dimension).then_some(&**r),
                false,
            ),
            Access::World(world) => {
                let dim = dimension(area.dimension).ok();
                (world.shares().find(|r| Some(r.dim) == dim), true)
            }
            _ => return Err(Status::UNAVAILABLE),
        };
        let row = (hi.x - lo.x) as usize;
        let layer = row * (hi.z - lo.z) as usize;
        for column in columns(area) {
            let corner = [column.x * 16, column.z * 16];
            let span = |lo: i32, hi: i32, corner: i32| {
                (lo - corner).max(0) as usize..(hi - corner).min(16) as usize
            };
            let sides = [span(lo.x, hi.x, corner[0]), span(lo.z, hi.z, corner[1])];
            let at = (corner[1] + sides[1].start as i32 - lo.z) as usize * row
                + (corner[0] + sides[0].start as i32 - lo.x) as usize;
            let out = &mut out[at..];
            match region.filter(|r| world_api::owns_chunk(r, column, whole)) {
                Some(r) => r.chunks.chunk(column).copy_blocks(
                    sides,
                    lo.y..hi.y,
                    out,
                    [row, layer],
                    Handle::MAX,
                ),
                None => {
                    for y in 0..(hi.y - lo.y) as usize {
                        for z in 0..sides[1].len() {
                            let at = y * layer + z * row;
                            out[at..at + sides[0].len()]
                                .fill(std::mem::MaybeUninit::new(Handle::MAX));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn query_region(&mut self, area: abi::Area, whole: bool) -> Result<&Region, Status> {
        let region = self.dimension_region(area.dimension)?;
        // A negative answer is meaningful only if the entire area is owned.
        if !columns(area).all(|pos| world_api::owns_chunk(region, pos, whole)) {
            return Err(Status::NOT_OWNED);
        }
        Ok(region)
    }

    pub(super) fn nearby_entities(
        &mut self,
        area: abi::Area,
        kind: Option<i32>,
    ) -> Result<Vec<abi::EntitySubject>, Status> {
        let region = self.query_region(area, matches!(self.access, Access::World(_)))?;
        // Use home chunks so large hit boxes crossing a border cannot duplicate a row.
        // Count residents before filtering. No full island scan or chunk materialization.
        let residents = columns(area).flat_map(|chunk| region.entities.chunk_members(chunk));
        let mut found = Vec::new();
        for (index, uid) in residents.enumerate() {
            if index >= 4096 {
                return Err(Status::REFUSED);
            }
            let Some(row) = region.entities.public_at(uid) else {
                continue;
            };
            if row.removed
                || !inside(area, row.position)
                || kind.is_some_and(|t| row.kind.entity_type() != t)
            {
                continue;
            }
            if found.len() == 256 {
                return Err(Status::REFUSED);
            }
            found.push(entity_events::subject(
                region.dim,
                mc_bamboo_blocks::entity::hooks::Subject::published(row),
            ));
        }
        found.sort_unstable_by_key(|row| row.entity);
        Ok(found)
    }

    pub(super) fn nearby_players(&mut self, area: abi::Area) -> Result<Vec<Handle>, Status> {
        let (lo, hi) = (area.min, area.max);
        let whole = matches!(self.access, Access::World(_));
        let region = self.query_region(area, whole)?;
        let center = |a: i32, b: i32| f64::from(a + b) * 0.5;
        let radius = f64::from((hi.x - lo.x).max(hi.z - lo.z)) * 0.5;
        let owner = region.plugins.as_ref().and_then(|p| p.owner.as_ref());
        let mut found = Vec::new();
        for (n, id) in region
            .player_grid
            .near(center(lo.x, hi.x), center(lo.z, hi.z), radius)
            .enumerate()
        {
            if n >= 4096 {
                return Err(Status::REFUSED);
            }
            if !whole && owner.is_some_and(|o| !o.players.contains(&id)) {
                continue;
            }
            let Some(p) = region.players.get(&id) else {
                continue;
            };
            if inside(area, p.position()) {
                if found.len() == 256 {
                    return Err(Status::REFUSED);
                }
                found.push(handle(id));
            }
        }
        found.sort_unstable();
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_states_have_canonical_round_trips() {
        for (i, block) in mc_bamboo_data::blocks::BLOCKS.iter().enumerate() {
            assert_eq!(parse(block.name), Ok(block.default_state.into()));
            for state in block.first_state..block.first_state + mc_bamboo_data::state_count(i) {
                let name = format(state.into()).unwrap();
                assert_eq!(parse(&name), Ok(state.into()), "{name}");
            }
        }
        assert_eq!(format(u64::MAX), Err(Status::NOT_FOUND));
        for input in [
            "minecraft:oak_log[axis=x,axis=z]",
            "minecraft:oak_log[axis=north]",
            "minecraft:stone[]",
            "minecraft:stone{}",
            "minecraft:stone[foo=1]",
            "minecraft:oak_log[axis=y] trailing",
        ] {
            assert!(parse(input).is_err(), "{input}");
        }
    }
}
