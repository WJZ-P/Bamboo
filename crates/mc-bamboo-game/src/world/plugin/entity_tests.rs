#[test]
fn entity_listener_mask_selects_the_world_random_stream() {
    use crate::world::tests::Harness;
    use mc_bamboo_blocks::BlockState;
    use mc_bamboo_blocks::entity::{
        Entity,
        mob::{MobType, nbt},
    };
    use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
    use mc_bamboo_data::blocks;

    fn run(threads: usize, hooks: Option<mc_bamboo_plugin::HookTable>) -> (i64, i64, bool) {
        let mut server = Harness::new_with_island_threads(2, false, 0);
        if let Some(hooks) = hooks {
            server.world.install_plugins(hooks, false);
        } else {
            server.region().hook_mask = 0;
            server.region().plugins = None;
        }
        server.ensure_loaded(&[ChunkPos::new(0, 0)]);
        let region = server.region();
        region.entities.set_entity_seeds(7);
        let pos = Vec3::new(8.5, -59.0, 8.5);
        let mut mob = Entity::by_mob_type(MobType::CopperGolem, pos);
        mob.with_mob(|_, mob| mob.no_ai = true);
        let uid = region.entities.spawn(mob);
        region.random.source().set_seed(42);
        let shoot = BlockPos::new(10, 70, 10);
        region.chunks.set_block(shoot.below(), blocks::DIRT);
        region.chunks.set_block(shoot, blocks::BAMBOO_SAPLING);
        let mut saved_weather_tick = 0;
        for _ in 0..2 {
            region.advance_tick();
            region.block_ticks.set_time(region.tick.game_time());
            crate::interaction::run_entity_ticks(threads, region, None);
            let entity = region.entities.get(uid).unwrap();
            let tag = nbt::write_mob(&entity.split()).unwrap();
            let mut from_disk = Entity::by_mob_type(MobType::CopperGolem, pos);
            nbt::load_into(&mut from_disk, &tag).unwrap();
            saved_weather_tick = from_disk
                .kind
                .mob()
                .unwrap()
                .copper_golem
                .next_weathering_tick;
            assert!(saved_weather_tick > 0);
        }
        region.advance_tick();
        region.block_ticks.set_time(region.tick.game_time());
        let seed = region.random.source().seed();
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        BlockState(blocks::BAMBOO_SAPLING).random_tick(&mut world, shoot);
        let grew = world.block_state(shoot.above()).is(blocks::BAMBOO);
        (seed, saved_weather_tick, grew)
    }

    let precise = run(0, None);
    let parallel = run(4, None);
    assert_eq!(precise, (204790973191750, 550582, true));
    assert_eq!(parallel, (25214903879, 530312, false));
    assert_eq!(run(4, Some(mc_bamboo_plugin::noop())), precise);
    assert_eq!(run(4, Some(mc_bamboo_plugin::parallel_noop())), parallel);
}
