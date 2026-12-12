use super::super::tests::Harness;
use crate::{
    menu::{self, Menu},
    merchant,
};
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::{Entity, mob::MobType};
use mc_bamboo_data::items;
use mc_bamboo_protocol::{
    item::ItemStack,
    merchant::{ItemCost, MerchantOffer},
    packet::play::GameMode,
};
use std::{path::Path, sync::Mutex};

struct Trader;
static SALES: Mutex<Vec<(abi::Handle, i32)>> = Mutex::new(Vec::new());
static SEEN: Mutex<Vec<(abi::Handle, i32, i32, i32)>> = Mutex::new(Vec::new());

impl Plugin for Trader {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::PLAYER_TRADE, abi::NORMAL, false, 0)?;
        reg.event(abi::TRADE_SELECT, abi::NORMAL, false, 0)?;
        Ok(Self)
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if let EventData::PlayerTrade(e) = event.data {
            assert_eq!((e.index, e.item, e.count), (0, items::APPLE, 3));
            assert_eq!(
                (e.cost_a, e.count_a, e.cost_b, e.count_b),
                (items::EMERALD, 2, items::BOOK, 1)
            );
            SALES.lock().unwrap().push((e.merchant, e.uses));
            assert_eq!(event.set_cancelled(e.uses == 1), Status::OK);
            return Ok(());
        }
        let EventData::TradeSelect(e) = event.data else {
            unreachable!()
        };
        SEEN.lock()
            .unwrap()
            .push((e.merchant, e.index, e.item, e.count));
        assert_eq!(event.set_cancelled(e.index == 1), Status::OK);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Trader, static_when = test);

fn offer(item: i32) -> MerchantOffer {
    MerchantOffer {
        base_cost_a: ItemCost::new(items::EMERALD, 2),
        cost_b: Some(ItemCost::new(items::BOOK, 1)),
        result: ItemStack::new(item, 3),
        uses: 0,
        max_uses: 3,
        reward_exp: false,
        special_price_diff: 0,
        demand: 0,
        price_multiplier: 0.0,
        xp: 1,
    }
}

#[test]
fn trade_selection_precedes_payment_and_requires_a_valid_merchant() {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let id = h.join_and_settle("Ash").id;
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("trader", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let region = h.region();
    let p = region.players.get_mut(&id).unwrap();
    p.game_mode = GameMode::Survival;
    p.inventory.slots[36] = ItemStack::new(items::EMERALD, 6);
    p.inventory.slots[37] = ItemStack::new(items::BOOK, 3);
    let mut vendor = Entity::by_mob_type(MobType::Villager, p.position());
    vendor.with_mob(|_, mob| {
        mob.villager.set_trading_player(Some(id.0));
        mob.villager.offers = Some(vec![offer(items::APPLE), offer(items::CARROT)]);
    });
    let uid = region.entities.spawn(vendor);
    let handle = crate::plugin::handle(crate::inbound::PlayerId(uid));
    region.menus.insert(id, Menu::merchant(7, uid));
    for bad in [i32::MIN, i32::MAX] {
        menu::on_select_trade(region, id, bad);
    }
    assert!(SEEN.lock().unwrap().is_empty());
    menu::on_select_trade(region, id, 0);
    let state = region.menus[&id].merchant.as_ref().unwrap();
    assert_eq!(
        state.payment,
        [
            ItemStack::new(items::EMERALD, 6),
            ItemStack::new(items::BOOK, 3)
        ]
    );
    assert_eq!(state.result, ItemStack::new(items::APPLE, 3));
    let previous = state.clone();
    let slots = region.players[&id].inventory.slots.clone();
    menu::on_select_trade(region, id, 1);
    assert_eq!(region.menus[&id].merchant.as_ref().unwrap(), &previous);
    assert_eq!(region.players[&id].inventory.slots, slots);
    use mc_bamboo_protocol::packet::play::{ContainerInput, HashedStack};
    let packet = |input, state_id| menu::ClickPacket {
        container_id: 7,
        state_id,
        slot: 2,
        button: 0,
        input,
        changed_slots: Default::default(),
        carried: HashedStack::Empty,
    };
    let uses = |r: &crate::region::Region| merchant::villager_offers(r, uid).unwrap()[0].uses;
    let state_id = region.menus[&id].state_id;
    menu::on_click(region, id, packet(ContainerInput::QuickMove, state_id));
    assert_eq!(*SALES.lock().unwrap(), [(handle, 0), (handle, 1)]);
    assert_eq!(uses(region), 0);
    assert!(region.menus[&id].carried().is_empty());
    assert_eq!(region.menus[&id].merchant.as_ref().unwrap(), &previous);
    assert_eq!(region.players[&id].inventory.slots, slots);
    let state_id = region.menus[&id].state_id;
    menu::on_click(region, id, packet(ContainerInput::Pickup, state_id));
    assert_eq!(
        *SALES.lock().unwrap(),
        [(handle, 0), (handle, 1), (handle, 0)]
    );
    assert_eq!(uses(region), 1);
    assert_eq!(
        region.menus[&id].carried(),
        &ItemStack::new(items::APPLE, 3)
    );
    let previous = region.menus[&id].merchant.as_ref().unwrap().clone();
    assert_eq!(
        previous.payment,
        [
            ItemStack::new(items::EMERALD, 4),
            ItemStack::new(items::BOOK, 2)
        ]
    );
    region.entities.with_mut(uid, |e| {
        e.with_mob(|_, mob| mob.villager.set_trading_player(None));
    });
    merchant::on_select_trade(region, id, 1);
    assert_eq!(region.menus[&id].merchant.as_ref().unwrap(), &previous);
    assert_eq!(
        *SEEN.lock().unwrap(),
        [(handle, 0, items::APPLE, 3), (handle, 1, items::CARROT, 3)]
    );
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
