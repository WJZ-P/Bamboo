use super::super::tests::Harness;
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_data::items;
use mc_bamboo_protocol::item::ItemStack;

struct Timers;
impl Plugin for Timers {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::PLAYER_ITEM_COOLDOWN, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if let EventData::PlayerItemCooldown(item, ticks, key) = event.data {
            match item {
                items::ENDER_PEARL => assert_eq!((ticks, key), (20, "minecraft:ender_pearl")),
                items::SHIELD => assert_eq!((ticks, key), (100, "test:shared")),
                _ => return Ok(()),
            }
            assert_eq!(event.set_cancelled(true), Status::OK);
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Timers, static_when = test);

#[test]
fn refused_cooldown_corrects_prediction_and_preserves_a_shared_timer() {
    let mut h = Harness::new(2);
    let c = h.join_and_settle("Pine");
    super::install_fixture(&mut h, bamboo_plugin_v1);
    h.tick();
    let r = h.region();
    let packet =
        crate::ender_pearl::apply_cooldown(r, c.id, &ItemStack::new(items::ENDER_PEARL, 1))
            .unwrap();
    assert_eq!(
        (packet.group.as_str(), packet.duration),
        ("minecraft:ender_pearl", 0)
    );
    let player = r.players.get_mut(&c.id).unwrap();
    assert!(!player.cooldowns.is_on_cooldown(items::ENDER_PEARL, None));
    let group = "test:shared";
    player.cooldowns.add(items::STICK, Some(group), 7);
    player.cooldowns.tick();
    let packet = crate::ender_pearl::start_cooldown(
        &r.extended_hooks,
        &mut r.plugins,
        r.global.time.0,
        player,
        items::SHIELD,
        Some(group.into()),
        100,
    );
    assert_eq!((packet.group.as_str(), packet.duration), (group, 6));
    assert_eq!(player.cooldowns.remaining(items::SHIELD, Some(group)), 6);
    let packet = crate::ender_pearl::start_cooldown(
        &r.extended_hooks,
        &mut r.plugins,
        r.global.time.0,
        player,
        items::GOAT_HORN,
        None,
        140,
    );
    assert_eq!(packet.duration, 140);
    assert_eq!(player.cooldowns.remaining(items::GOAT_HORN, None), 140);
}
