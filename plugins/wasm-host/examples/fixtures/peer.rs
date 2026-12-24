//! Second guest uses the same keys without sharing the first component's authority.
use bamboo_wasm::{AttributeModifier, DataTarget, Manifest, Plugin, Registrar, Status, abi, api};
struct Peer {
    request: u64,
}
impl Plugin for Peer {
    const MANIFEST: Manifest = Manifest::new("peer", "1.0.0").single();
    fn load(_: &str, r: &Registrar) -> Result<Self, Status> {
        r.command("peer", 0, 0)?;
        Ok(Self { request: 0 })
    }
    fn on_task(&mut self, _: u64, user: u64) -> Result<(), Status> {
        const RETURN: u64 = 1 << 63;
        if user & RETURN == 0 {
            assert_eq!(api::game_tick(), Err(Status::NO_CONTEXT));
            api::run_global(1, user | RETURN)
        } else {
            api::game_tick()?;
            api::message(user & !RETURN, "async-complete")
        }
    }
    fn on_command(&mut self, p: u64, args: &str, _: u64) -> Result<(), Status> {
        let op = args.trim();
        let hp = api::registry_id(abi::REGISTRY_ATTRIBUTE, "minecraft:max_health")?;
        let player = DataTarget::player(p);
        match op {
            "async" => api::run_async(p)?,
            "menu" => {
                let stack =
                    api::new_item(api::registry_id(abi::REGISTRY_ITEM, "minecraft:apple")?, 1)?;
                let mut slots = [None; 9];
                slots[4] = Some(stack);
                let window = api::open_chest(p, "Component menu", &slots, 97)?;
                assert_eq!(api::chest_user(p, window)?, 97);
                assert_eq!(api::finish_chest(p, window, ""), Err(Status::REFUSED));
            }
            // 主动停用自己。 / Asks to be disabled.
            "fail" => return Err(Status::PANICKED),
            "order" => {
                assert_eq!(api::island_value(u64::MAX)?, None);
                api::set_island_value(u64::MAX, "peer")?;
                assert!(api::plugin_enabled("wasm.parity")?);
                assert_eq!(api::service_provider("shop.debit")?, "wasm.parity");
                assert_eq!(api::currency_provider("coin")?, "wasm.parity");
                let alice = abi::Uuid { high: 1, low: 2 };
                assert_eq!(api::deposit("coin", alice, 999, 2), Err(Status::REFUSED));
                assert_eq!(api::balance("coin", alice)?, 500);
                assert_eq!(api::clear_attribute_modifiers(player, hp)?, 0);
                api::set_attribute_modifier(
                    player,
                    hp,
                    "shared",
                    AttributeModifier {
                        amount: 3.,
                        operation: abi::MODIFIER_ADD,
                    },
                )?;
                assert_eq!(api::hidden_count(p)?, 0);
                assert_eq!(api::boss_bar("notice").unwrap_err(), Status::NOT_FOUND);
                self.request = api::service_request("shop.debit", 1, "order-101", 100)?;
                assert_eq!(api::service_next("shop.debit"), Err(Status::REFUSED));
            }
            "receipt" => {
                assert_eq!(api::service_response(self.request)?, "accepted");
                api::service_cancel(self.request)?;
                assert_eq!(api::currency_supply("coin")?, 380);
                assert_eq!(api::attribute_modifier(player, hp, "shared")?.amount, 3.);
                assert_eq!(api::attribute(player, hp)?.value, 23.);
            }
            _ => return Err(Status::INVALID),
        }
        api::message(p, op)
    }
}
bamboo_wasm::export!(Peer);
