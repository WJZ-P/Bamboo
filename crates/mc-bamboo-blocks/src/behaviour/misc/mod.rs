//! 其余方块：雪层、蜡烛、蜡烛蛋糕、蛋糕、海泡菜、海龟蛋、脚手架、滴水石锥、紫晶簇、混凝土粉末、
//! 下落方块、炼药锅、堆肥桶、花盆、火、液体、耕地、土径、树叶、海绵、TNT、重生锚，以及不属于
//! 其他家族的类。
//!
//! 一个文件放一组官方类，文件头写着里面有哪些类。这里只有分派和几个类共用的小函数。

mod amethyst;
pub mod beacon;
mod cake;
pub(crate) mod candle;
mod cauldron;
mod composter;
pub mod conduit_entity;

pub use cauldron::handle_entity_on_fire_inside;
pub(crate) use cauldron::use_bucket as use_cauldron_bucket;
pub(crate) use composter::{
    MAX_LEVEL as COMPOST_MAX_LEVEL, READY as COMPOST_READY, compost_empty, compost_fill,
    extract_produce, roll_layers as roll_compost_layers,
};
mod copper;
mod crafter;
pub(crate) mod creaking_heart;
pub mod creaking_heart_entity;
pub mod decorated_pot;
pub mod end_gateway;
mod facing;
pub(crate) mod falling;
pub(crate) mod fire;
mod flower_pot;
mod frogspawn;
mod frosted_ice;
mod hanging;
mod jukebox;
mod leaves;
mod liquid;
mod menu;
mod nylium;
mod portal;
mod potent_sulfur;
pub mod projectile_hit;
mod pumpkin;
mod redstone;
mod redstone_ore;
mod respawn_anchor;
mod scaffolding;
mod sculk;
pub mod sculk_catalyst;
pub mod sculk_entity;
pub mod sculk_shrieker;
mod sea_pickle;
mod sniffer_egg;
mod snow;
mod soil;
mod speleothem;
mod sponge;
mod structure_block;
pub mod test_block;
mod tnt;
pub(crate) mod turtle_egg;
pub mod warden;
mod waterlogged;

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::BlockClass;

use self::{
    amethyst::{AmethystCluster, BuddingAmethyst},
    cake::{Cake, CandleCake},
    candle::Candle,
    cauldron::Cauldron,
    composter::Composter,
    copper::{CopperBulb, CopperGolemStatue, WeatheringCopperFull, WeatheringCopperGolemStatue},
    crafter::Crafter,
    creaking_heart::CreakingHeart,
    decorated_pot::DecoratedPot,
    end_gateway::EndGateway,
    facing::{EndPortalFrame, Vault},
    falling::{Brushable, ConcretePowder, DragonEgg, Falling},
    fire::{Fire, SoulFire},
    flower_pot::FlowerPot,
    frogspawn::Frogspawn,
    frosted_ice::{FrostedIce, Ice},
    hanging::{HangingMoss, ShelfMushroom, SporeBlossom},
    jukebox::Jukebox,
    leaves::Leaves,
    liquid::{BubbleColumn, Liquid},
    menu::{Beacon, BrewingStand, Menu},
    nylium::{Netherrack, Nylium},
    portal::NetherPortal,
    potent_sulfur::PotentSulfur,
    pumpkin::Pumpkin,
    redstone::{Powered, RedstoneLamp, Target},
    redstone_ore::RedstoneOre,
    respawn_anchor::RespawnAnchor,
    scaffolding::Scaffolding,
    sculk::{CalibratedSculkSensor, SculkCatalyst, SculkSensor, SculkShrieker},
    sea_pickle::SeaPickle,
    snow::{PowderSnow, SnowLayer},
    soil::{BonemealFeaturePlacer, DirtPath, Farmland, RootedDirt},
    speleothem::Speleothem,
    sponge::{Sponge, WetSponge},
    structure_block::{Jigsaw, Structure},
    test_block::TestBlock,
    tnt::Tnt,
    turtle_egg::TurtleEgg,
    waterlogged::{Barrier, Conduit, DriedGhast, Light, Waterlogged},
};
use super::{Behaviour, Plain};
use crate::{state::BlockState, world::World};

/// 这个家族里类到行为的分派。新版本多出来、还没移植的类是 `None`。
pub(super) const fn of(class: BlockClass) -> Option<&'static dyn Behaviour> {
    use BlockClass as C;

    match class {
        C::AmethystClusterBlock => Some(&AmethystCluster),
        C::BarrierBlock => Some(&Barrier),
        C::HeavyCoreBlock
        | C::MangroveRootsBlock
        | C::WaterloggedTransparentBlock
        | C::WeatheringCopperGrateBlock => Some(&Waterlogged),
        C::BeaconBlock => Some(&Beacon),
        C::CartographyTableBlock
        | C::CraftingTableBlock
        | C::EnchantingTableBlock
        | C::SmithingTableBlock => Some(&Menu),
        C::BrewingStandBlock => Some(&BrewingStand),
        C::BrushableBlock => Some(&Brushable),
        C::ColoredFallingBlock | C::SandBlock => Some(&Falling),
        C::BubbleColumnBlock => Some(&BubbleColumn),
        C::CakeBlock => Some(&Cake),
        C::CalibratedSculkSensorBlock => Some(&CalibratedSculkSensor),
        C::CandleBlock => Some(&Candle),
        C::CandleCakeBlock => Some(&CandleCake),
        C::CauldronBlock | C::LavaCauldronBlock | C::LayeredCauldronBlock => Some(&Cauldron),
        C::ComposterBlock => Some(&Composter),
        C::ConcretePowderBlock => Some(&ConcretePowder),
        C::ConduitBlock => Some(&Conduit),
        C::CopperBulbBlock | C::WeatheringCopperBulbBlock => Some(&CopperBulb),
        C::CopperGolemStatueBlock => Some(&CopperGolemStatue),
        C::CrafterBlock => Some(&Crafter),
        C::CreakingHeartBlock => Some(&CreakingHeart),
        C::DecoratedPotBlock => Some(&DecoratedPot),
        C::DragonEggBlock => Some(&DragonEgg),
        C::DriedGhastBlock => Some(&DriedGhast),
        C::EndGatewayBlock => Some(&EndGateway),
        C::EndPortalFrameBlock => Some(&EndPortalFrame),
        C::FarmlandBlock => Some(&Farmland),
        C::FireBlock => Some(&Fire),
        C::FlowerPotBlock => Some(&FlowerPot),
        C::FrogspawnBlock => Some(&Frogspawn),
        C::FrostedIceBlock => Some(&FrostedIce),
        C::HangingMossBlock => Some(&HangingMoss),
        C::JukeboxBlock => Some(&Jukebox),
        C::LeavesBlock
        | C::MangroveLeavesBlock
        | C::TintedParticleLeavesBlock
        | C::UntintedParticleLeavesBlock => Some(&Leaves),
        C::LightBlock => Some(&Light),
        C::LiquidBlock => Some(&Liquid),
        C::NetherPortalBlock => Some(&NetherPortal),
        C::PathBlock => Some(&DirtPath),
        C::PointedDripstoneBlock | C::SulfurSpikeBlock => Some(&Speleothem),
        C::PotentSulfurBlock => Some(&PotentSulfur),
        C::PowderSnowBlock => Some(&PowderSnow),
        C::PoweredBlock => Some(&Powered),
        C::PumpkinBlock => Some(&Pumpkin),
        C::RedStoneOreBlock => Some(&RedstoneOre),
        C::RedstoneLampBlock => Some(&RedstoneLamp),
        C::RespawnAnchorBlock => Some(&RespawnAnchor),
        C::ScaffoldingBlock => Some(&Scaffolding),
        C::SculkCatalystBlock => Some(&SculkCatalyst),
        C::SculkSensorBlock => Some(&SculkSensor),
        C::SculkShriekerBlock => Some(&SculkShrieker),
        C::SeaPickleBlock => Some(&SeaPickle),
        C::ShelfMushroomBlock => Some(&ShelfMushroom),
        C::SnowLayerBlock => Some(&SnowLayer),
        C::SoulFireBlock => Some(&SoulFire),
        C::SpongeBlock => Some(&Sponge),
        C::WetSpongeBlock => Some(&WetSponge),
        C::SporeBlossomBlock => Some(&SporeBlossom),
        C::TargetBlock => Some(&Target),
        C::TestBlock => Some(&TestBlock),
        C::TntBlock => Some(&Tnt),
        C::TurtleEggBlock => Some(&TurtleEgg),
        C::VaultBlock => Some(&Vault),
        C::WeatheringCopperGolemStatueBlock => Some(&WeatheringCopperGolemStatue),
        C::BuddingAmethystBlock => Some(&BuddingAmethyst),
        C::IceBlock => Some(&Ice),
        C::NetherrackBlock => Some(&Netherrack),
        C::NyliumBlock => Some(&Nylium),
        C::RootedDirtBlock => Some(&RootedDirt),
        C::BonemealableFeaturePlacerBlock => Some(&BonemealFeaturePlacer),
        C::WeatheringCopperFullBlock => Some(&WeatheringCopperFull),
        // 官方这些类不覆盖 `Behaviour` 的任何方法，只有形状或者和范围无关的东西。
        C::AirBlock
        | C::AmethystBlock
        | C::Block
        | C::CryingObsidianBlock
        | C::DropExperienceBlock
        | C::EndPortalBlock
        | C::HalfTransparentBlock
        | C::HoneyBlock
        | C::InfestedBlock
        | C::MagmaBlock
        | C::MudBlock
        | C::SculkBlock
        | C::SlimeBlock
        | C::SoulSandBlock
        | C::SpawnerBlock
        | C::StainedGlassBlock
        | C::StructureVoidBlock
        | C::TintedGlassBlock
        | C::TransparentBlock
        | C::TrialSpawnerBlock
        | C::WebBlock => Some(&Plain),
        C::SnifferEggBlock => Some(&sniffer_egg::SnifferEgg),
        C::JigsawBlock => Some(&Jigsaw),
        C::StructureBlock => Some(&Structure),
        // 测试实例方块不做（游戏测试框架不在范围内）。
        //
        // The test instance block is not modelled (the game test framework is out of scope).
        C::TestInstanceBlock => Some(&Plain),
        _ => None,
    }
}

/// `FallingBlockEntity.fall`：这一格只剩流体，方块本身变成实体从这一格的中心开始掉。
///
/// 脚手架和滴水石锥自己也调它，它们不是 `FallingBlock`。
fn fall(world: &mut World, pos: BlockPos, state: BlockState) -> i32 {
    world.spawn_falling_block(pos, state)
}

#[cfg(test)]
mod test_support {
    use mc_bamboo_core::BlockPos;

    use crate::{
        BlockState, BlockTicks, TickPriority, World, run_scheduled_ticks, testing::TestLevel,
    };

    /// 直接放下一个方块，走完 `onPlace` 和全部连锁。
    pub(super) fn set(level: &mut TestLevel, pos: BlockPos, state: BlockState) {
        let mut ticks = BlockTicks::new();
        World::new(level, &mut ticks).set_block_and_update(pos, state);
    }

    /// 运行这一格的计划刻。
    pub(super) fn tick(level: &mut TestLevel, pos: BlockPos) {
        let mut ticks = BlockTicks::new();
        let block = level.get(pos).block_id();
        ticks.schedule(pos, block, 1, TickPriority::Normal);
        run_scheduled_ticks(level, &mut ticks, 1);
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::blocks;

    use crate::behaviour::{Family, family_of, is_ported};

    #[test]
    fn every_class_of_the_family_is_ported() {
        let unported: Vec<_> = blocks::BLOCKS
            .iter()
            .filter(|block| family_of(block.class) == Family::Misc && !is_ported(block.class))
            .map(|block| block.name)
            .collect();
        assert_eq!(unported, Vec::<&str>::new());
    }
}
