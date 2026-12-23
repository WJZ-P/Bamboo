//! 生物走路放的声音：自己的、脚下方块的，还是没有。
//!
//! What a mob's footsteps play: its own sound, the block's, or nothing.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::{Mob, MobEvent, MobType, motion};
use crate::{
    BlockTicks, World,
    entity::{Entity, ctx::PreciseCtx},
    state::BlockState,
    testing::TestLevel,
};

const STONE: (&str, f32) = ("minecraft:block.stone.step", 0.15);

/// 在石头上往前走两格，返回放过的声音和音量。
///
/// Walks two blocks over stone and returns the sounds played with their volumes.
fn walk(kind: MobType, setup: impl Fn(&mut Mob)) -> Vec<(&'static str, f32)> {
    let mut level = TestLevel::new();
    for x in -8..=8 {
        for z in -8..=8 {
            level.set(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
        }
    }
    let mut schedule = BlockTicks::new();
    let mut world = World::new(&mut level, &mut schedule);
    let mut entity = Entity::by_mob_type(kind, Vec3::new(0.5, 64.0, 0.5));
    entity.on_ground = true;
    let id = entity.id;
    entity
        .with_mob(|me, mob| {
            setup(mob);
            let mut ctx = PreciseCtx::new(&mut world, id);
            for _ in 0..20 {
                motion::move_living(me, mob, &mut ctx, Vec3::new(0.1, -0.08, 0.0));
            }
            mob.events
                .iter()
                .filter_map(|event| match event {
                    MobEvent::Sound { sound, volume, .. } => Some((*sound, *volume)),
                    _ => None,
                })
                .collect()
        })
        .expect("mob row")
}

/// 没有重写 `playStepSound` 的放脚下方块的声音，不是牛的。
///
/// Mobs that do not override `playStepSound` play the block's sound, not a cow's.
#[test]
fn villagers_foxes_and_illagers_step_with_the_block_sound() {
    for kind in [
        MobType::Villager,
        MobType::WanderingTrader,
        MobType::Rabbit,
        MobType::Fox,
        MobType::Cat,
        MobType::Vindicator,
        MobType::Evoker,
        MobType::Illusioner,
        MobType::SnowGolem,
        MobType::Creeper,
        MobType::Axolotl,
    ] {
        assert_eq!(walk(kind, |_| {}), [STONE], "{kind:?}");
    }
}

/// 铁傀儡的脚步声音量是 1，监守者是 10，其余自己有声音的是 0.15。
///
/// Iron golems step at volume 1, wardens at 10 and the rest with their own sound at 0.15.
#[test]
fn golems_and_wardens_step_louder() {
    for (kind, sound, volume) in [
        (MobType::IronGolem, "minecraft:entity.iron_golem.step", 1.0),
        (MobType::Warden, "minecraft:entity.warden.step", 10.0),
        (MobType::Zombie, "minecraft:entity.zombie.step", 0.15),
        (MobType::Cow, "minecraft:entity.cow.step", 0.15),
        (MobType::Pig, "minecraft:entity.pig.step", 0.15),
        (MobType::Wolf, "minecraft:entity.wolf.step", 0.15),
        (MobType::Turtle, "minecraft:entity.turtle.shamble", 0.15),
        (
            MobType::CopperGolem,
            "minecraft:entity.copper_golem.step",
            1.0,
        ),
    ] {
        let heard = walk(kind, |_| {});
        assert!(!heard.is_empty(), "{kind:?}");
        assert!(
            heard.iter().all(|step| *step == (sound, volume)),
            "{kind:?} {heard:?}"
        );
    }
}

/// `playStepSound` 是空方法的，和移动不出声的，走路没有声音。
///
/// Mobs with an empty `playStepSound`, and those moving silently, make no footsteps.
#[test]
fn allays_happy_ghasts_breezes_and_shulkers_step_silently() {
    for kind in [
        MobType::Allay,
        MobType::HappyGhast,
        MobType::Bee,
        MobType::Cod,
        MobType::Nautilus,
        MobType::Breeze,
        MobType::Shulker,
        MobType::Guardian,
        MobType::Silverfish,
    ] {
        assert_eq!(walk(kind, |_| {}), [], "{kind:?}");
    }
}

/// `SulfurCube.playStepSound`：吞着方块的时候不出声。
///
/// `SulfurCube.playStepSound`: silent while it holds a block.
#[test]
fn a_sulfur_cube_holding_a_block_steps_silently() {
    assert_eq!(walk(MobType::SulfurCube, |_| {}), [STONE]);
    let holding = |mob: &mut Mob| {
        let stone = ItemStack::new(mc_bamboo_data::items::STONE, 1);
        mob.equipment.set(EquipmentSlot::Body, stone);
    };
    assert_eq!(walk(MobType::SulfurCube, holding), []);
}
