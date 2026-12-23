//! 方块状态的固定资料，查静态表，任何线程都行。
//! Fixed facts about block states from static tables, on any thread.
use mc_bamboo_data::{BlockAncestor, PathType, facts};
use mc_bamboo_plugin::BlocksAnywhere;

use super::{super::*, Shared, template::Template};

/// 单独悬在空中站不住的状态，也就是官方 `canSurvive` 要看四周的。
/// States that cannot stay alone in mid-air, the ones whose vanilla `canSurvive` looks around.
fn needs_support() -> Box<[u64]> {
    let mut region = Region::new(2, 20, false);
    region.chunks = mc_bamboo_world::store::ChunkStore::flat();
    let (mut level, ticks) = region.block_level();
    let world = BlockWorld::new(&mut level, ticks);
    let total = mc_bamboo_data::blocks::TOTAL_STATES;
    let mut bits = vec![0u64; total.div_ceil(64) as usize].into_boxed_slice();
    let high = BlockPos::new(8, 200, 8);
    for state in 0..total {
        if !BlockState(state).can_survive(&world, high) {
            bits[state as usize / 64] |= 1 << (state % 64);
        }
    }
    bits
}

fn flags(state: u32, support: &[u64]) -> u32 {
    let block = BlockState(state);
    let fact = |bit: u64| mc_bamboo_data::state_facts(state) & bit != 0;
    let supported = support[state as usize / 64] >> (state % 64) & 1 != 0;
    let wet = mc_bamboo_data::state_fluid(state).amount != 0;
    let hurts = matches!(
        mc_bamboo_data::path_type_of_state(state),
        Some(
            PathType::Fire
                | PathType::Lava
                | PathType::Damaging
                | PathType::DamageCautious
                | PathType::PowderSnow
        )
    );
    [
        (fact(facts::AIR), abi::BLOCK_IS_AIR),
        (fact(facts::SOLID), abi::BLOCK_IS_SOLID),
        (fact(facts::COLLISION_FULL_BLOCK), abi::BLOCK_IS_FULL),
        (fact(facts::REPLACEABLE), abi::BLOCK_IS_REPLACEABLE),
        (fact(facts::LIQUID), abi::BLOCK_IS_FLUID),
        (wet && !fact(facts::LIQUID), abi::BLOCK_IS_WATERLOGGED),
        (block.has_block_entity(), abi::BLOCK_HAS_ENTITY),
        (supported, abi::BLOCK_NEEDS_SUPPORT),
        (block.is_a(BlockAncestor::Fallable), abi::BLOCK_FALLS),
        (hurts, abi::BLOCK_HURTS),
    ]
    .into_iter()
    .filter(|&(yes, _)| yes)
    .fold(0, |all, (_, bit)| all | bit)
}

impl BlocksAnywhere for Shared {
    fn block_info(&self, state: Handle) -> Result<abi::BlockInfo, Status> {
        let state = state as u32;
        let id = mc_bamboo_data::block_id_of_state(state)
            .ok_or_else(|| fail!(INVALID, "there is no block state {state}"))?;
        let block = &mc_bamboo_data::blocks::BLOCKS[id];
        // 能不能站住要查标签。后台线程和插件自己的线程没有绑定世界数据，借开服时那份。
        // Whether a block can stay reads tags. Background threads and the plugin's own have no
        // world data bound and borrow the generation of startup. Merely being bound is not enough:
        // in release builds an earlier read binds the built-in tags to such a thread for good.
        let support = self.support.get_or_init(|| {
            let _bound = (!self.data.is_current()).then(|| self.data.bind());
            needs_support()
        });
        Ok(abi::BlockInfo {
            flags: flags(state, support),
            block: id as i32,
            first_state: block.first_state.into(),
            state_count: mc_bamboo_data::state_count(id),
            map_color: mc_bamboo_data::state_map_color(state).into(),
            light: mc_bamboo_data::light_emission(state).into(),
            hardness: block.destroy_time,
            blast_resistance: block.explosion_resistance,
            ..Default::default()
        })
    }

    fn turn_state(&self, state: Handle, rotation: u8, mirror: u8) -> Result<Handle, Status> {
        // 先镜像再转，和官方放模板同序，也就是 `place_structure` 的结果。
        // Mirror before rotating, the vanilla order for structures and so of `place_structure`.
        let state = mc_bamboo_data::state_mirror(state as u32, mirror.into());
        Ok(mc_bamboo_data::state_rotation(state, rotation.into()).into())
    }

    fn decode_structure(&self, plugin: usize, file: &[u8]) -> Result<Handle, Status> {
        self.structures.insert(plugin, Template::decode(file)?)
    }

    fn encode_structure(&self, plugin: usize, structure: Handle) -> Result<Vec<u8>, Status> {
        self.structures.encode(plugin, structure)
    }

    fn structure_info(
        &self,
        plugin: usize,
        structure: Handle,
    ) -> Result<abi::StructureInfo, Status> {
        Ok(self.structures.get(plugin, structure)?.info())
    }

    fn free_structure(&self, plugin: usize, structure: Handle) -> Result<(), Status> {
        self.structures.remove(plugin, structure)
    }
}
