//! 固定工作量下分别统计玩家和容器路径的线程分配次数。
//! Count thread allocations for fixed workloads on player and container paths.
use super::super::tests::Harness;
use crate::{alloc_count::allocations, entity_sync, movement, plugin};
use mc_bamboo_blocks::{
    BlockState, HopperEntity, World, dispenser,
    entity::{Entity, EntityKind, ctx, minecart::MinecartKind},
    hopper,
    state::{FACING, FACING_HOPPER},
    world::UPDATE_ALL,
};
use mc_bamboo_core::{BlockPos, DimId, Direction, Vec3};
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::item::ItemStack;
use std::hint::black_box;

const N: usize = 512;

#[test]
fn hot_path_allocations() {
    let mut h = Harness::new_with_island_threads(2, false, 0);
    let c = h.join_and_settle("Pine");
    let id = c.id;
    let island = h.world.islands.island_of_player(id).unwrap();
    let r = h.region();
    let start = r.players[&id].position();
    let near = Vec3::new(start.x + 0.125, start.y, start.z);
    let (_, motion) = allocations(|| {
        for i in 0..N {
            let dest = if i % 2 == 0 { near } else { start };
            movement::on_move_player(r, id, Some(dest), Some((i as f32, 0.0)), true, false);
            movement::on_client_tick_end(r, id);
        }
    });
    assert_eq!(r.players[&id].position(), start);
    assert_eq!(r.players[&id].yaw, 151.0);
    let up = Vec3::new(start.x, start.y + 0.42, start.z);
    let (_, jumps) = allocations(|| {
        for _ in 0..N {
            movement::on_move_player(r, id, Some(up), None, false, false);
            movement::on_client_tick_end(r, id);
            movement::on_move_player(r, id, Some(start), None, true, false);
            movement::on_client_tick_end(r, id);
        }
    });
    assert_eq!(
        r.players[&id]
            .item_use_stats
            .counter
            .get(crate::stats::Stat::custom(
                mc_bamboo_data::registries::custom_stat::JUMP
            )),
        N as i32
    );
    let (_, teleport) = allocations(|| {
        for _ in 0..N {
            assert!(!plugin::refuses_teleport(
                r,
                id,
                DimId::Overworld,
                black_box(near),
                0
            ));
            assert!(!plugin::refuses_teleport(
                r,
                id,
                DimId::Nether,
                black_box(near),
                0
            ));
        }
    });
    let (_, input) = allocations(|| {
        for i in 0..N {
            entity_sync::on_player_input(r, id, (i & 1) as u8);
        }
    });
    assert_eq!(r.players[&id].sync.last_input_flags, 1);
    let settings: Vec<_> = (0..N)
        .map(|i| {
            let mut options = r.players[&id].client.clone();
            if i % 2 == 0 {
                options.language = "zh_cn".into();
            }
            options
        })
        .collect();
    let (_, options) = allocations(|| {
        for next in settings {
            h.world.on_client_information(island, id, next);
        }
    });
    let r = h.region();
    let (mut level, ticks) = r.block_level();
    let mut world = World::new(&mut level, ticks);
    let funnel = BlockPos::new(4, 80, 4);
    let dropper = BlockPos::new(8, 80, 4);
    let above = BlockPos::new(12, 81, 4);
    let down = BlockState(blocks::DROPPER).with(FACING, Direction::Down);
    world.set_block(
        funnel,
        BlockState(blocks::HOPPER).with(FACING_HOPPER, Direction::Down),
        UPDATE_ALL,
    );
    world.set_block(dropper, down, UPDATE_ALL);
    for pos in [funnel.below(), funnel.above(), dropper.below(), above] {
        world.set_block(pos, BlockState(blocks::CHEST), UPDATE_ALL);
    }
    drop(world);
    use crate::{
        container::{ContainerKind, entry_in},
        region::Region,
    };
    let put = |r: &mut Region, pos, count| {
        let kind = if pos == funnel {
            ContainerKind::Hopper
        } else if pos == dropper {
            ContainerKind::Dropper
        } else {
            ContainerKind::Chest
        };
        entry_in(&mut r.containers, pos, kind).slots[0] = ItemStack::new(items::DIRT, count);
    };
    let count = |r: &Region, pos| r.containers.get(&pos).map_or(0, |v| v.slots[0].count);
    let mut hopper = HopperEntity::new(funnel);
    put(r, funnel, 1);
    let (_, push_pull) = allocations(|| {
        for _ in 0..N {
            put(r, funnel.above(), 1);
            put(r, funnel.below(), 1);
            hopper.set_cooldown(0);
            let (mut level, ticks) = r.block_level();
            let mut world = World::new(&mut level, ticks);
            hopper::push_items_tick(&mut world, funnel, &mut hopper);
            assert_eq!(hopper.cooldown_time(), 8);
        }
    });
    assert_eq!(count(r, funnel.above()), 0);
    assert_eq!(count(r, funnel), 1);
    assert_eq!(count(r, funnel.below()), 2);
    let (_, dispense) = allocations(|| {
        for _ in 0..N {
            put(r, dropper, 1);
            put(r, dropper.below(), 1);
            let (mut level, ticks) = r.block_level();
            let mut world = World::new(&mut level, ticks);
            dispenser::dispense_from(&mut world, dropper, down);
        }
    });
    assert_eq!(count(r, dropper.below()), 2);
    // 已知箱子无需再读一次全部槽位来确认存在。
    // A known chest needs no extra slot scan to establish its presence.
    let (level, _) = r.block_level();
    assert!(mc_bamboo_blocks::level::Level::known_container(
        &level,
        dropper.below()
    ));
    assert!(!mc_bamboo_blocks::level::Level::known_container(
        &level,
        dropper.above()
    ));
    let mut cart = Entity::minecart(MinecartKind::Hopper, Vec3::new(12.5, 80.0625, 4.5));
    let (_, suction) = allocations(|| {
        for _ in 0..N {
            put(r, above, 1);
            let EntityKind::Minecart(data) = &mut cart.kind else {
                unreachable!()
            };
            data.consumed_item_this_frame = false;
            data.items[0] = ItemStack::empty();
            let (mut level, ticks) = r.block_level();
            let mut world = World::new(&mut level, ticks);
            ctx::apply(ctx::Command::MinecartHopperSuck, &mut cart, &mut world);
        }
    });
    assert_eq!(count(r, above), 0);
    let EntityKind::Minecart(data) = &cart.kind else {
        unreachable!()
    };
    assert_eq!(data.items[0].count, 1);
    println!(
        "rounds={N} motion={motion} jumps={jumps} teleport_pair={teleport} input={input} options={options} hopper={push_pull} dropper={dispense} cart={suction}"
    );
}

#[test]
fn status_path_allocations() {
    use mc_bamboo_blocks::{
        BlockHit,
        entity::mob::{effects::EffectInstance, interact::MobInteractRequest, leash},
    };
    use mc_bamboo_core::Hand;
    use mc_bamboo_data::registries::mob_effect::SPEED;
    let mut h = Harness::new_with_island_threads(2, false, 0);
    let c = h.join_and_settle("Pine");
    let id = c.id;
    let r = h.region();
    let index = r
        .global
        .data
        .advancements
        .tree()
        .index("minecraft:story/root")
        .unwrap();
    r.players.get_mut(&id).unwrap().inventory.slots[36] = ItemStack::new(items::CRAFTING_TABLE, 1);
    let (_, grants) = allocations(|| {
        for count in 0..N as i32 {
            r.players.get_mut(&id).unwrap().inventory.slots[36].count = 1 + count % 2;
            crate::inventory_triggers::broadcast(r, id);
            assert!(r.players.get_mut(&id).unwrap().advancements.revoke(
                r.global.data.advancements.tree(),
                index,
                "crafting_table"
            ));
        }
    });
    r.players.get_mut(&id).unwrap().inventory.slots[36] = ItemStack::new(items::GOAT_HORN, 1);
    let (_, timers) = allocations(|| {
        for _ in 0..N {
            r.players.get_mut(&id).unwrap().cooldowns = Default::default();
            assert!(crate::player_horn::use_horn(r, id, Hand::Main));
            assert!(
                r.players[&id]
                    .cooldowns
                    .is_on_cooldown(items::GOAT_HORN, None)
            );
        }
    });
    r.players.get_mut(&id).unwrap().inventory.slots[36] = ItemStack::empty();
    let (_, potions) = allocations(|| {
        for _ in 0..N {
            assert!(crate::player_effects::give(
                r,
                id,
                EffectInstance::new(SPEED, 1)
            ));
            crate::player_effects::tick(r);
            assert!(!r.players[&id].effects.has(SPEED));
        }
    });
    let actor = crate::interaction::actor_of(&r.players[&id], id);
    let pos = BlockPos::new(6, -60, 8);
    let hit = BlockHit {
        pos,
        face: Direction::Up,
        location: Vec3::new(6.5, -59., 8.5),
        inside: false,
    };
    let cow = r.entities.spawn(Entity::cow(Vec3::new(9.5, -60., 8.5)));
    // UUID 索引的分片散列每个进程不同。用这批掉落物预热分片，再回放同一组实体种子。
    // Warm UUID shards with the same drops and replay their seeds across process-specific hashes.
    let drop_pos = Vec3::new(4.5, -60., 8.5);
    r.entities.set_entity_seeds(1234);
    let drops: Vec<_> = (0..N)
        .map(|_| {
            let drop = r
                .entities
                .prepare(Entity::ground_item(drop_pos, leash::lead_item()));
            assert!(r.entities.claim_uuid(drop.uuid, drop.id));
            (drop.uuid, drop.id)
        })
        .collect();
    for &(uuid, uid) in &drops {
        r.entities.release_uuid(uuid, uid);
    }
    r.entities.set_entity_seeds(1234);
    let hooks = r.entities.hooks.clone();
    let (mut level, ticks) = r.block_level();
    World::new(&mut level, ticks).set_block(pos, BlockState(blocks::OAK_SIGN), UPDATE_ALL);
    let (_, signs) = allocations(|| {
        for _ in 0..N {
            let outcome =
                mc_bamboo_blocks::use_item_on(&mut level, ticks, &actor, Hand::Main, &hit);
            assert!(
                outcome
                    .effects
                    .iter()
                    .any(|e| matches!(e, mc_bamboo_blocks::level::Effect::OpenSignEditor { .. }))
            );
        }
    });
    let mut world = World::new(&mut level, ticks);
    let (_, mob) = allocations(|| {
        for _ in 0..N {
            assert!(world.add_mob_effect(cow, EffectInstance::new(SPEED, 10)));
            assert!(world.clear_mob_effects(cow, None));
        }
    });
    let lead = MobInteractRequest {
        player_uid: id.0,
        player_uuid: actor.uuid,
        hand: Hand::Main,
        held: ItemStack::new(items::LEAD, 1),
        other_item: items::AIR,
        creative: true,
        position: actor.position,
        player_height: 1.8,
        sneaking: false,
        difficulty: 2,
        hit_pos: None,
        spectator: false,
    };
    let (_, ties) = allocations(|| {
        for _ in 0..N {
            assert!(world.interact_mob(cow, &lead).result.consumes_action());
            assert!(world.interact_mob(cow, &lead).result.consumes_action());
        }
    });
    let mut row = Entity::cow(drop_pos);
    row.id = 900_000;
    let mut ctx = ctx::PreciseCtx::new(&mut world, row.id);
    let (_, breaks) = hooks.scope(|| {
        allocations(|| {
            for _ in 0..N {
                row.with_mob(|me, mob| {
                    leash::set_leashed_to(mob, 900_001, leash::LeashDelayed::Entity([7; 16]));
                    leash::tick_leash(me, mob, &mut ctx);
                    assert_eq!(leash::leash_holder(mob), None);
                })
                .unwrap();
            }
        })
    });
    assert!(
        drops
            .iter()
            .all(|(uuid, _)| r.entities.registered_uid(uuid).is_some())
    );
    println!(
        "rounds={N} grants={grants} timers={timers} potions={potions} signs={signs} mob={mob} ties={ties} breaks={breaks}"
    );
}

#[test]
fn action_path_allocations() {
    use mc_bamboo_blocks::entity::area_effect_cloud::{self, AreaEffectCloud};
    use mc_bamboo_data::registries::potion;
    use mc_bamboo_protocol::packet::play::HumanoidArm;
    let mut h = Harness::new_with_island_threads(2, false, 0);
    let id = h.join_and_settle("Willow").id;
    let island = h.world.islands.island_of_player(id).unwrap();
    let r = h.region();
    let settings: Vec<_> = (0..N)
        .map(|i| {
            let mut next = r.players[&id].client.clone();
            next.main_hand = if i % 2 == 0 {
                HumanoidArm::Right
            } else {
                HumanoidArm::Left
            };
            next
        })
        .collect();
    let (_, hand) = allocations(|| {
        for next in settings {
            h.world.on_client_information(island, id, next);
        }
    });
    let r = h.region();
    let (_, armor) = allocations(|| {
        for i in 0..N {
            let p = r.players.get_mut(&id).unwrap();
            p.inventory.slots[6] = if i % 2 == 0 {
                ItemStack::empty()
            } else {
                ItemStack::new(items::ELYTRA, 1)
            };
            entity_sync::send_equipment_changes(r);
            entity_sync::send_equipment_changes(r);
        }
    });
    let (_, posture) = allocations(|| {
        for _ in 0..N {
            let p = r.players.get_mut(&id).unwrap();
            p.on_ground = false;
            p.motion.swimming = true;
            p.sync.set_fall_flying(false);
            crate::player_move::finish_tick(r);
            assert!(!r.players[&id].motion.swimming);
            assert!(crate::player_glide::try_start(r, id));
        }
    });
    let push = Vec3::new(0.5, 0.25, -1.);
    let (_, velocity) = allocations(|| {
        for _ in 0..N {
            r.players.get_mut(&id).unwrap().motion.delta = Vec3::default();
            assert_eq!(
                crate::player_hurt::push_player(&mut r.hurt_parts(), id, push),
                Some(push)
            );
        }
    });
    let pos = BlockPos::new(4, -60, 4);
    let center = Vec3::new(4.5, -60., 4.5);
    let mut cow = Entity::cow(center);
    cow.kind.mob_mut().unwrap().no_ai = true;
    r.entities.set_entity_seeds(4321);
    let cow = r.entities.spawn(cow);
    let (mut level, ticks) = r.block_level();
    let mut world = World::new(&mut level, ticks);
    world.set_block(pos.below(), BlockState(blocks::STONE), UPDATE_ALL);
    world.set_block(pos, BlockState(blocks::STONE_PRESSURE_PLATE), UPDATE_ALL);
    let cloud = world.spawn_entity(area_effect_cloud::entity(
        center,
        AreaEffectCloud {
            potion: Some(potion::SWIFTNESS),
            duration: 1000,
            wait_time: 0,
            reapplication_delay: 5,
            ..Default::default()
        },
    ));
    let (_, contacts) = allocations(|| {
        for _ in 0..N {
            world.set_block(pos, BlockState(blocks::STONE_PRESSURE_PLATE), UPDATE_ALL);
            world.tick_entities();
            assert_ne!(world.block_state(pos).0, blocks::STONE_PRESSURE_PLATE);
        }
    });
    let EntityKind::AreaEffectCloud(data) = &world.entity(cloud).unwrap().kind else {
        panic!()
    };
    assert!(data.victims.iter().any(|(uid, _)| *uid == cow));
    let (_, knockback) = allocations(|| {
        for _ in 0..N {
            assert!(world.knockback_mob(cow, 0.6, 1., 0.));
        }
    });
    assert!(world.entity(cow).unwrap().delta.x < -1.);
    println!(
        "rounds={N} hand={hand} armor={armor} posture={posture} velocity={velocity} contacts={contacts} knockback={knockback}"
    );
}

#[test]
#[ignore = "固定次数的方块监听位检查 / Fixed block subscription workload"]
fn block_subscription_cost() {
    use super::super::entity_phase_bench::process_counters;
    use mc_bamboo_blocks::block_hooks;
    let mut h = Harness::new_with_island_threads(2, false, 0);
    assert!(h.world.plugins.is_none());
    let _client = h.join_and_settle("Maple");
    let (mut level, ticks) = h.region().block_level();
    let world = World::new(&mut level, ticks);
    const ROUNDS: usize = 1_000_000;
    // 每次从不透明引用读位，防止循环外提。 / Hide each reference to keep the reads in the loop.
    let before = process_counters();
    let (hits, count) = allocations(|| {
        let mut hits = 0;
        for _ in 0..ROUNDS {
            for watched in [
                black_box(&world).watches(block_hooks::EXPLODE),
                black_box(&world).watches(block_hooks::ENTITY_CHANGE),
                black_box(&world).watches(block_hooks::MOVE | block_hooks::SEARCH),
                black_box(&world).watches(block_hooks::TRIGGER),
                black_box(&world).watches(block_hooks::PLACE_ENTITY),
            ] {
                if watched {
                    hits += black_box(1);
                }
            }
        }
        hits
    });
    let instructions = before.zip(process_counters()).map(|((a, _), (b, _))| b - a);
    assert_eq!((hits, count), (0, 0));
    println!(
        "rounds={ROUNDS} checks={} hits={hits} allocations={count} instructions={instructions:?}",
        ROUNDS * 5
    );
}
