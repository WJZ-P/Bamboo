use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::{EntityKind, fishing_hook::FishHookState};
use mc_bamboo_core::{Hand, Vec3};
use mc_bamboo_data::items;
use mc_bamboo_protocol::{item::ItemStack, packet::play::GameMode};
use std::{
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

use super::super::tests::Harness;

/// 第一次抛竿拒绝，钓到的东西换成一颗钻石，空收一律拒绝。
/// Refuses the first cast, turns every catch into one diamond and refuses empty reel-ins.
struct Angler(Api);
/// 收到的状态 / States seen.
static SEEN: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static CASTS: AtomicU32 = AtomicU32::new(0);

impl Plugin for Angler {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::PLAYER_FISH, abi::NORMAL, false, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let EventData::PlayerFish(fish) = event.data else {
            return Ok(());
        };
        assert_eq!(self.0.set_event_amount(0), Err(Status::UNAVAILABLE));
        assert_eq!(self.0.set_event_blocks(&[]), Err(Status::UNAVAILABLE));
        if fish.state != abi::FISH_CAUGHT_FISH {
            assert_eq!(self.0.set_event_items(&[]), Err(Status::UNAVAILABLE));
            assert!(matches!(self.0.event_items(), Err(Status::UNAVAILABLE)));
        }
        let mut seen = SEEN.lock().unwrap();
        let first = !seen.contains(&fish.state);
        seen.push(fish.state);
        drop(seen);
        match fish.state {
            abi::FISH_LURED | abi::FISH_BITE | abi::FISH_FAILED_ATTEMPT => {
                assert_ne!(fish.hook, 0);
                assert_eq!(fish.caught, 0);
                assert_eq!(fish.hand, Hand::Off as u8);
                if fish.state == abi::FISH_FAILED_ATTEMPT {
                    assert_eq!(event.set_cancelled(true), Status::INVALID);
                } else if first {
                    assert_eq!(event.set_cancelled(true), Status::OK);
                }
            }
            abi::FISH_CAST => {
                assert_eq!(fish.hook, 0);
                if CASTS.fetch_add(1, Ordering::Relaxed) == 0 {
                    event.set_cancelled(true);
                }
            }
            abi::FISH_CAUGHT_FISH => {
                assert_ne!(fish.hook, 0);
                assert!(!self.0.event_items()?.is_empty());
                self.0.set_event_items(&[abi::Item {
                    id: items::DIAMOND,
                    count: 1,
                }])?;
            }
            abi::FISH_REEL_IN | abi::FISH_IN_GROUND => {
                event.set_cancelled(true);
            }
            _ => {}
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Angler, static_when = test);

/// 真插件经桥处理钓鱼：第一次抛竿被拒绝时没有浮漂；钓到的东西换成钻石；空收被拒绝时浮漂
/// 还在、钓竿不掉耐久。
///
/// A real plugin handles fishing: a refused first cast leaves no bobber, a catch becomes a
/// diamond, and a refused empty reel-in keeps the bobber and the rod's durability.
#[test]
fn a_real_plugin_shapes_fishing() {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let client = h.join_and_settle("Angler");
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("angler", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let region = h.region();
    let pos = region.players[&client.id].position();
    let slot = {
        let player = region.players.get_mut(&client.id).expect("player");
        player.game_mode = GameMode::Survival;
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] = ItemStack::new(items::FISHING_ROD, 1);
        slot
    };
    let fishing = |region: &crate::region::Region| region.players[&client.id].fishing;
    let rod_damage = |region: &crate::region::Region| {
        mc_bamboo_blocks::durability::damage_of(&region.players[&client.id].inventory.slots[slot])
    };

    // 第一次抛竿被拒绝。 / The first cast is refused.
    assert!(crate::player_fishing::use_rod(
        region,
        client.id,
        Hand::Main
    ));
    assert_eq!(fishing(region), None);

    // 第二次抛出去，咬钩时收竿：钓到的换成钻石。
    // The second cast goes out; reeling in on a bite yields the diamond.
    assert!(crate::player_fishing::use_rod(
        region,
        client.id,
        Hand::Main
    ));
    let hook_uid = fishing(region).expect("bobber cast");
    let mut hook = region.entities.take(hook_uid).expect("bobber");
    hook.position = Vec3::new(pos.x, pos.y + 0.5, pos.z + 2.0);
    hook.on_ground = false;
    if let EntityKind::FishingHook(state) = &mut hook.kind {
        state.state = FishHookState::Bobbing;
        state.nibble = 20;
        state.biting = true;
        state.open_water = true;
    }
    region.entities.put(hook);
    assert!(crate::player_fishing::use_rod(
        region,
        client.id,
        Hand::Main
    ));
    assert_eq!(fishing(region), None);
    let caught: Vec<(i32, i32)> = region
        .entities
        .iter()
        .filter_map(|entity| entity.ground().map(|g| (g.stack.item, g.stack.count)))
        .collect();
    assert_eq!(caught, vec![(items::DIAMOND, 1)]);
    assert_eq!(rod_damage(region), Some(1));

    // 再抛一次，空收被拒绝：浮漂还在，钓竿不掉耐久。
    // Cast again; the empty reel-in is refused, keeping the bobber and the durability.
    assert!(crate::player_fishing::use_rod(
        region,
        client.id,
        Hand::Main
    ));
    let hook_uid = fishing(region).expect("bobber cast");
    assert!(crate::player_fishing::use_rod(
        region,
        client.id,
        Hand::Main
    ));
    assert_eq!(fishing(region), Some(hook_uid));
    assert!(region.entities.get(hook_uid).is_some());
    assert_eq!(rod_damage(region), Some(1));

    let seen = std::mem::take(&mut *SEEN.lock().unwrap());
    assert_eq!(
        seen,
        vec![
            abi::FISH_CAST,
            abi::FISH_CAST,
            abi::FISH_CAUGHT_FISH,
            abi::FISH_CAST,
            seen[4],
        ]
    );
    assert!(matches!(seen[4], abi::FISH_REEL_IN | abi::FISH_IN_GROUND));
    // 浮漂还在，换手后每次只推进一个边界。第一次引诱和咬钩都被拒绝。
    // Keep the bobber, change hands and cross one boundary per tick. Refuse each first attempt.
    let inv = &mut region.players.get_mut(&client.id).unwrap().inventory;
    let off = inv.hand_slot(Hand::Off);
    inv.slots.swap(slot, off);
    let water = mc_bamboo_core::BlockPos::containing(pos).above().above();
    region
        .chunks
        .set_block(water, mc_bamboo_data::blocks::WATER);
    let mut step = |lured, hooked, nibble| {
        let mut row = region.entities.take(hook_uid).unwrap();
        row.position = Vec3::new(
            f64::from(water.x) + 0.5,
            f64::from(water.y) + 0.5,
            f64::from(water.z) + 0.5,
        );
        row.delta = Vec3::default();
        row.on_ground = false;
        let EntityKind::FishingHook(hook) = &mut row.kind else {
            unreachable!()
        };
        hook.state = FishHookState::Bobbing;
        hook.time_until_lured = lured;
        hook.time_until_hooked = hooked;
        hook.nibble = nibble;
        hook.biting = nibble > 0;
        region.entities.put(row);
        region.advance_tick();
        region.block_ticks.set_time(region.tick.game_time());
        // 浮漂刻留在并行驱动上。 / The bobber tick stays on the parallel driver.
        assert!(!crate::interaction::run_entity_ticks_with_mode(4, region, None).1);
        let row = region.entities.get(hook_uid).unwrap();
        let EntityKind::FishingHook(hook) = &row.kind else {
            unreachable!()
        };
        (
            hook.time_until_lured,
            hook.time_until_hooked,
            hook.nibble,
            hook.biting,
        )
    };
    assert_eq!(step(1, 0, 0), (0, 0, 0, false));
    assert!(matches!(step(1, 0, 0), (0, 20..=80, 0, false)));
    assert_eq!(step(0, 1, 0), (0, 0, 0, false));
    assert!(matches!(step(0, 1, 0), (0, 0, 20..=40, true)));
    assert_eq!(step(2, 3, 1), (0, 0, 0, false));
    assert_eq!(
        *SEEN.lock().unwrap(),
        [
            abi::FISH_LURED,
            abi::FISH_LURED,
            abi::FISH_BITE,
            abi::FISH_BITE,
            abi::FISH_FAILED_ATTEMPT
        ]
    );
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
