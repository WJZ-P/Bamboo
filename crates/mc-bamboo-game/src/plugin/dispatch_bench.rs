//! 冻结表跨原生入口的开销；release 下手动运行。 / Measure frozen native dispatch in release.
use super::*;
use std::{hint::black_box, time::Instant};

#[test]
#[ignore = "release 微基准 / release microbenchmark"]
fn dispatch_bench() {
    let table = mc_bamboo_plugin::noop();
    let lease = Lease::default();
    let rounds = 2_000_000;
    let player = PlayerId(123);
    let message = "hello, world";
    let pos = BlockPos::new(-12, 64, 32);
    let dim = DimId::Overworld;
    let state = BlockState(123);
    macro_rules! measure {
        ($ty:ident $(, $field:ident: $value:expr)*) => {{
            #[allow(clippy::needless_update)]
            let make = || abi::$ty {
                header: header::<abi::$ty>(),
                player: handle(black_box(player)),
                $($field: $value,)*
                ..Default::default()
            };
            let start = Instant::now();
            for _ in 0..rounds {
                black_box(make());
            }
            let construction = start.elapsed().as_nanos() as f64 / f64::from(rounds);
            let mut event = make();
            let start = Instant::now();
            for _ in 0..rounds {
                black_box(unsafe {
                    table.dispatch(black_box(&mut event), &mut (), Some(black_box(&lease)))
                });
            }
            let dispatch = start.elapsed().as_nanos() as f64 / f64::from(rounds);
            println!(
                "{} construct={construction:.2} ns dispatch={dispatch:.2} ns",
                stringify!($ty)
            );
        }};
    }
    measure!(PlayerJoin);
    measure!(PlayerQuit);
    measure!(PlayerChat, text: abi::Str::borrowed(black_box(message)));
    measure!(PlayerCommand, text: abi::Str::borrowed(black_box(message)));
    measure!(BlockBreak, dimension: black_box(dim).index() as u64, pos: position(black_box(pos)),
        previous: u64::from(black_box(state).0));
    measure!(BlockPlace, dimension: black_box(dim).index() as u64, pos: position(black_box(pos)),
        previous: u64::from(black_box(state).0), placed: u64::from(black_box(BlockState(456)).0));
    measure!(BucketFill, dimension: black_box(8), pos: position(black_box(pos)), previous: black_box(8), proposed: black_box(8), item: black_box(1), hand: black_box(1));
    measure!(BucketEmpty, dimension: black_box(8), pos: position(black_box(pos)), previous: black_box(8), proposed: black_box(8), item: black_box(1), hand: black_box(1));
    measure!(UseBlock, dimension: black_box(8), pos: position(black_box(pos)), face: black_box(1), hand: black_box(1), item: black_box(1));
    measure!(UseAir, dimension: black_box(8), pos: position(black_box(pos)), hand: black_box(1), item: black_box(1));
    measure!(UseEntity, dimension: black_box(8), pos: position(black_box(pos)), entity: black_box(1), hand: black_box(1), item: black_box(1));
    measure!(SignEdit, dimension: black_box(8), pos: position(black_box(pos)), side: black_box(1), first: abi::Str::borrowed(black_box(message)), second: abi::Str::borrowed(black_box(message)), third: abi::Str::borrowed(black_box(message)), fourth: abi::Str::borrowed(black_box(message)));
    measure!(MoveBlock, from: abi::Location { dimension: black_box(0), x: black_box(8.5), y: black_box(64.0), z: black_box(8.5) }, to: abi::Location { dimension: black_box(0), x: black_box(8.5), y: black_box(64.0), z: black_box(8.5) });
    measure!(MoveChunk, from: abi::Location { dimension: black_box(0), x: black_box(8.5), y: black_box(64.0), z: black_box(8.5) }, to: abi::Location { dimension: black_box(0), x: black_box(8.5), y: black_box(64.0), z: black_box(8.5) });
    measure!(PlayerTeleport, from: abi::Location { dimension: black_box(0), x: black_box(8.5), y: black_box(64.0), z: black_box(8.5) }, to: abi::Location { dimension: black_box(0), x: black_box(8.5), y: black_box(64.0), z: black_box(8.5) });
    measure!(ChangeDimension, from: abi::Location { dimension: black_box(0), x: black_box(8.5), y: black_box(64.0), z: black_box(8.5) }, to: abi::Location { dimension: black_box(0), x: black_box(8.5), y: black_box(64.0), z: black_box(8.5) });
    measure!(PlayerRespawn, location: abi::Location { dimension: black_box(0), x: black_box(8.5), y: black_box(64.0), z: black_box(8.5) });
    measure!(ChangeGameMode, previous: black_box(1), proposed: black_box(1));
    measure!(PlayerDeath, damage_type: black_box(1));
    measure!(PlayerHurt, damage_type: black_box(1), amount: black_box(1.0));
    measure!(FoodChange, previous: black_box(1), proposed: black_box(1), previous_saturation: black_box(3.0), saturation: black_box(2.0));
    measure!(ExperienceChange, old_level: black_box(1), old_progress: black_box(1.0), level: black_box(1), progress: black_box(1.0), old_total: black_box(1), total: black_box(2));
    measure!(InventoryClick, container: black_box(1), slot: black_box(1), button: black_box(1), input: black_box(1));
    measure!(ContainerOpen, menu_type: black_box(1));
    measure!(ContainerClose, container: black_box(1));
    measure!(ItemDrop, item: black_box(1), count: black_box(1));
    let subject = abi::EntitySubject {
        entity: 17,
        entity_type: 8,
        ..Default::default()
    };
    measure!(HeldSlotChange, previous: black_box(1), proposed: black_box(1));
    measure!(ItemConsume, hand: black_box(1), item: black_box(1), count: black_box(1));
    measure!(InventoryDrag, container: black_box(1), mode: black_box(1), item: black_box(1), count: black_box(1), slots: black_box(abi::Bytes::borrowed(&[1,0])));
    measure!(CraftResult, container: black_box(1), menu_type: black_box(1), slot: black_box(1), item: black_box(1), count: black_box(1));
    measure!(EntityTame, subject: black_box(subject), owner_uuid: black_box(abi::Uuid::default()));
    measure!(EntityBreed, subject: black_box(subject), parent: black_box(8), partner: black_box(8));
    measure!(ProjectileHit, subject: black_box(subject), target: black_box(8), pos: black_box(position(pos)), face: black_box(1));
    measure!(TargetChange, subject: black_box(subject), previous: black_box(8), proposed: black_box(8));
    measure!(EntityRide, rider: black_box(8), vehicle: black_box(8), mounting: black_box(1), can_cancel: black_box(1), reason: black_box(1));
    measure!(EntitySpawn, subject: black_box(subject), reason: black_box(abi::SPAWN_NATURAL));
    measure!(EntityRemove, subject: black_box(subject), reason: black_box(abi::REMOVE_DESPAWN));
    measure!(EntityHurt, subject: black_box(subject), damage_type: black_box(1), amount: black_box(2.0), attacker: black_box(8), attacker_uuid: black_box(abi::Uuid::default()));
    measure!(EntityDeath, subject: black_box(subject), damage_type: black_box(1), attacker: black_box(8), attacker_uuid: black_box(abi::Uuid::default()));
    measure!(PlayerAttackEntity, subject: black_box(subject));
    measure!(ItemPickup, entity: black_box(1), item: black_box(1), count: black_box(1));
}

#[test]
#[ignore = "release 微基准 / release microbenchmark"]
fn hot_dispatch_bench() {
    let table = mc_bamboo_plugin::noop();
    let lease = Lease::default();
    // 只测冻结的监听表。空插件的启用钩子依赖世界调度器，这里没有世界。
    // Measure the frozen listeners only. The enable hook needs a world scheduler.
    const ROUNDS: u32 = 1_000_000;
    macro_rules! measure {
        ($kind:ident $(, $field:ident: $value:expr)*) => {{
            let mut event = abi::$kind {
                header: header::<abi::$kind>(),
                $($field: $value,)*
                ..Default::default()
            };
            assert!(table.listens(event.header.kind));
            let mut run = || {
                black_box(unsafe {
                    table.dispatch(black_box(&mut event), &mut (), Some(black_box(&lease)))
                });
            };
            for _ in 0..1024 {
                run();
            }
            let before = table.plugins()[0].timing().1;
            let start = Instant::now();
            let (_, count) = crate::alloc_count::allocations(|| {
                for _ in 0..ROUNDS {
                    run();
                }
            });
            let ns = start.elapsed().as_nanos() as f64 / f64::from(ROUNDS);
            println!(
                "{} dispatch={ns:.2} ns allocations={count} rounds={ROUNDS}",
                stringify!($kind)
            );
            assert_eq!(table.plugins()[0].timing().1 - before, u64::from(ROUNDS));
            assert_eq!(count, 0);
        }};
    }
    measure!(AdvancementCriterion,advancement:abi::Str::borrowed("minecraft:story/root"),criterion:abi::Str::borrowed("crafting_table"));
    measure!(AdvancementDone,advancement:abi::Str::borrowed("minecraft:story/root"));
    measure!(PlayerOpenSign);
    measure!(PlayerItemCooldown,group:abi::Str::borrowed("minecraft:goat_horn"));
    measure!(PlayerLeashEntity);
    measure!(PlayerUnleashEntity);
    measure!(EntityUnleash);
    measure!(EntityPotionEffect);
    measure!(EntityKnockback);
    measure!(EntityDropItem);
    measure!(EntityToggleGlide);
    measure!(EntityToggleSwim);
    measure!(EntityInteract);
    measure!(PlayerItemFrameChange);
    measure!(PlayerNameEntity);
    measure!(PlayerRiptide);
    measure!(PlayerElytraBoost);
    measure!(PlayerArmorChange);
    measure!(PlayerSetSpawn);
    measure!(PlayerStopUsingItem);
    measure!(PotionSplash);
    measure!(LingeringPotionSplash);
    measure!(AreaEffectCloudApply);
    measure!(ExpBottle);
    measure!(FireworkExplode);
    measure!(EntityPlace);
    measure!(SheepDyeWool);
    measure!(SheepRegrowWool);
    measure!(SlimeSplit);
    measure!(CreeperPower);
    measure!(PigZap);
    measure!(StriderTemperatureChange);
    measure!(BatToggleSleep);
    measure!(PiglinBarter);
    measure!(VillagerCareerChange);
    measure!(VillagerAcquireTrade);
    measure!(VillagerReplenishTrade);
    measure!(HorseJump);
    measure!(EntityEnterLoveMode);
    measure!(EntitySpellCast);
    measure!(PlayerChangedMainHand);
    measure!(PlayerReadyArrow);
    measure!(PlayerVelocity);
    measure!(PlayerFlowerPotManipulate);
    measure!(PlayerMove);
    measure!(PlayerTeleport);
    measure!(ChangeDimension);
    measure!(InventorySearch);
    measure!(InventoryMoveItem);
    measure!(InventoryPickupItem);
    measure!(ClientOptions,language:abi::Str::borrowed("zh_cn"));
    measure!(LocaleChange,previous:abi::Str::borrowed("en_us"),language:abi::Str::borrowed("zh_cn"));
    measure!(ResourcePackStatus);
    measure!(PlayerInput);
    measure!(PlayerJump);
    measure!(PlayerKick,reason:abi::Bytes::borrowed(&[8,0,1,65]));
}
