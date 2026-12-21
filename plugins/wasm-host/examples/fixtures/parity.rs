//! End-to-end component example: control an entity, run an AI goal and a versioned service.
use bamboo_wasm::{
    AttributeModifier, BossBarEdit, DataTarget, Event, EventData, Location, Manifest, Plugin,
    Registrar, ScoreboardEdit, Status, abi, api, kind, priority,
};

struct Parity {
    mob: u64,
    turns: u32,
    changes: u32,
    hits: u32,
    actor: u64,
}
const ALICE: abi::Uuid = abi::Uuid { high: 1, low: 2 };
fn target() -> Location {
    Location {
        dimension: 0,
        x: 12.5,
        y: -60.,
        z: 8.5,
    }
}

impl Plugin for Parity {
    const MANIFEST: Manifest = Manifest::new("parity", "1.0.0").single();
    fn load(_: &str, r: &Registrar) -> Result<Self, Status> {
        r.command("parity", 0, 0)?;
        r.channel("bamboo:parity")?;
        for k in [
            kind::PLAYER_HURT,
            kind::PLAYER_HEALTH_CHANGE,
            kind::ENTITY_ATTRIBUTE_CHANGE,
            kind::ENTITY_FLAGS_CHANGE,
            kind::ENTITY_EQUIPMENT_CHANGE,
        ] {
            r.event(k, priority::NORMAL, false, 0)?;
        }
        Ok(Self {
            mob: 0,
            turns: 0,
            changes: 0,
            hits: 0,
            actor: 0,
        })
    }
    fn enable(&mut self) -> Result<(), Status> {
        api::register_service("shop.debit", 1)?;
        api::open_currency("coin", 2)?;
        api::deposit("coin", ALICE, 500, 1)?;
        Ok(())
    }
    fn on_event(&mut self, e: &mut Event, _: u64) -> Result<(), Status> {
        match &e.data {
            EventData::PlayerHurt(hit)
                if hit.player == self.actor
                    && hit.damage_type
                        == api::registry_id(abi::REGISTRY_DAMAGE_TYPE, "minecraft:on_fire")? =>
            {
                assert_eq!(api::damage_source()?.editable, 1);
                api::set_event_damage(2.)?;
                self.hits += 1;
            }
            EventData::PlayerHealthChange(c) if c.player == self.actor && c.current == 18. => {
                self.changes |= 1
            }
            EventData::EntityFlagsChange(c) if c.subject.entity == self.mob => self.changes |= 2,
            EventData::EntityAttributeChange(c) if c.subject.entity == self.mob => {
                self.changes |= 4
            }
            EventData::EntityEquipmentChange(c)
                if c.subject.entity == self.mob && c.slot == abi::EQUIP_HEAD =>
            {
                self.changes |= 8
            }
            _ => {}
        }
        Ok(())
    }
    fn on_task(&mut self, mob: u64, user: u64) -> Result<(), Status> {
        assert_eq!((mob, user), (self.mob, 77));
        self.turns += 1;
        if self.turns == 1 {
            api::navigate_to(mob, target(), 1.1, 0, 200)?;
        }
        Ok(())
    }
    fn on_command(&mut self, p: u64, args: &str, _: u64) -> Result<(), Status> {
        let op = args.trim();
        let hp = api::registry_id(abi::REGISTRY_ATTRIBUTE, "minecraft:max_health")?;
        let player = DataTarget::player(p);
        match op {
            "cleanup" => {
                assert!(!api::plugin_enabled("wasm.peer")?);
                let health = api::attribute(player, hp)?;
                assert_eq!(health.value, health.default_base);
                assert_eq!(api::currency_supply("coin")?, 380);
            }
            "spawn" => {
                api::set_island_value(u64::MAX, "parity")?;
                api::set_game_mode(p, 0)?;
                self.mob = api::spawn_entity(
                    api::registry_id(abi::REGISTRY_ENTITY_TYPE, "minecraft:cow")?,
                    Location { x: 4.5, ..target() },
                )?;
                api::set_home(self.mob, Location { x: 4.5, ..target() })?;
                api::set_attribute_modifier(
                    player,
                    hp,
                    "shared",
                    AttributeModifier {
                        amount: 5.,
                        operation: abi::MODIFIER_ADD,
                    },
                )?;
                api::set_clock_paused(0, true)?;
                api::set_world_time(0, 6100)?;
                api::set_weather(0, abi::WEATHER_RAIN, 1000)?;
                api::set_border_size(0, 512., 0)?;
                api::edit_scoreboard(ScoreboardEdit::AddObjective("points", "dummy", None))?;
                api::edit_scoreboard(ScoreboardEdit::SetScore("points", "Alex", 17))?;
                api::edit_boss_bar("notice", BossBarEdit::Create(r#"{"text":"Patrol"}"#))?;
            }
            "equip" => {
                let mob = self.mob;
                let t = DataTarget::entity(mob);
                assert!(api::entity_ai(mob)?);
                assert!(api::entity_bounds(t)?.min_y < api::eye_location(t)?.y);
                api::set_attribute_base(t, hp, 30.)?;
                api::set_mob_flag(mob, abi::MOB_GLOWING, true)?;
                api::set_equipment_drop_chance(mob, abi::EQUIP_HEAD, 0.2)?;
                let helmet = api::new_item(
                    api::registry_id(abi::REGISTRY_ITEM, "minecraft:iron_helmet")?,
                    1,
                )?;
                let restored = api::decode_item(&helmet.encode()?)?;
                api::write_slot(t, abi::EQUIP_HEAD, restored)?;
                api::hide_from(p, t)?;
                assert!(api::is_hidden_by_me(p, t)?);
                assert_eq!(api::world_clock(0)?.ticks, 6100);
                assert_eq!(api::world_weather(0)?.kind, abi::WEATHER_RAIN);
                assert_eq!(api::world_border(0)?.size, 512.);
                assert_eq!(api::score("points", "Alex")?, 17);
                assert_eq!(api::boss_bar("notice")?.title, "Patrol");
                api::add_goal(mob, 1, 3, 77)?;
            }
            "reply" => {
                assert_eq!(api::island_value(u64::MAX)?.as_deref(), Some("parity"));
                let id = api::service_next("shop.debit")?;
                assert_eq!(api::service_sender(id)?, "wasm.peer");
                assert_eq!(api::service_payload(id)?, "order-101");
                assert_eq!(api::withdraw("coin", ALICE, 120, 101)?, 2);
                api::service_reply(id, "accepted")?;
                assert_eq!(api::attribute(player, hp)?.value, 28.);
                assert_eq!(api::attribute_modifier(player, hp, "shared")?.amount, 5.);
                assert_eq!(api::clear_attribute_modifiers(player, hp)?, 1);
                assert_eq!(api::attribute(player, hp)?.value, 23.);
                api::show_to(p, DataTarget::entity(self.mob))?;
            }
            "fire" => {
                self.actor = p;
                api::set_food(
                    p,
                    abi::Food {
                        level: 14,
                        saturation: 1.,
                    },
                )?;
                api::set_health(p, 20.)?;
                api::set_damage_cooldown(player, 0)?;
                api::set_fire_ticks(player, 40)?;
            }
            "result" => {
                api::set_fire_ticks(player, 0)?;
                assert_eq!(api::health(p)?, 18.);
                assert_eq!(self.hits, 1);
                assert_eq!(self.changes, 15);
                assert!(self.turns > 5);
                assert_eq!(api::navigation(self.mob)?.state, abi::NAV_ARRIVED);
                api::remove_goal(self.mob, 77)?;
            }
            _ => return Err(Status::INVALID),
        }
        api::message(p, op)
    }
}
bamboo_wasm::export!(Parity);
