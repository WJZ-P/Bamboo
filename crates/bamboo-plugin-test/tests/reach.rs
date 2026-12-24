//! 玩家和生物走同一批接口：手里和身上的格、末影箱、速度、药水效果、攻击目标。
//! Players and mobs share one set of calls: hand and armour slots, the ender chest, velocity,
//! effects and attack targets.
use bamboo_plugin::{Api, DataTarget, Plugin, Registrar, Status, abi};
use bamboo_plugin_test::{Mode, Output, World};

struct Reach(Api);
impl Reach {
    fn try_all(&self, player: u64) -> Result<(), Status> {
        let api = self.0;
        let me = DataTarget::player(player);
        let item = |name| api.registry_id(abi::REGISTRY_ITEM, name);
        let kind = |name| api.registry_id(abi::REGISTRY_ENTITY_TYPE, name);
        let at = {
            let p = api.player(player)?;
            abi::Location {
                dimension: p.dimension,
                x: p.x + 2.,
                y: p.y,
                z: p.z,
            }
        };

        // 手里那一格就是选中的快捷栏格。 / The hand is the selected hotbar slot.
        let sword = api.new_item(item("minecraft:diamond_sword")?, 1)?;
        api.write_slot(me, abi::EQUIP_MAIN_HAND, sword)?;
        assert_eq!(
            api.inventory_slot(player, 0)?.id,
            item("minecraft:diamond_sword")?
        );
        assert_eq!(api.inventory_slot(player, abi::EQUIP_MAIN_HAND)?.count, 1);
        let hat = api.new_item(item("minecraft:leather_helmet")?, 1)?;
        api.write_slot(me, abi::EQUIP_HEAD, hat)?;
        assert_eq!(
            api.inventory_slot(player, 39)?.id,
            item("minecraft:leather_helmet")?
        );
        // 末影箱用官方的格号。 / The ender chest by its official slot ids.
        api.write_slot(me, 200, api.new_item(item("minecraft:apple")?, 5)?)?;
        assert_eq!(api.copy_slot(me, 200)?.info(api)?.count, 5);
        assert!(api.copy_slot(me, 5000).is_err());

        let push = abi::Velocity {
            x: 0.5,
            y: 0.4,
            z: 0.,
        };
        api.set_entity_velocity(player, push)?;
        assert_eq!(api.entity_velocity(player)?, push);

        let cow = api.spawn_entity(kind("minecraft:cow")?, at)?;
        let slow = abi::MobEffect {
            id: api.registry_id(abi::REGISTRY_EFFECT, "minecraft:slowness")?,
            duration: 200,
            amplifier: 2,
            particles: 1,
            icon: 1,
            ambient: 0,
        };
        for target in [player, cow] {
            api.add_effect(target, slow)?;
            assert_eq!(api.effect(target, slow.id)?.amplifier, 2);
            api.remove_effect(target, slow.id)?;
            assert_eq!(api.effect(target, slow.id).err(), Some(Status::NOT_FOUND));
        }

        let prey = api.entity_subject(cow)?.uuid;
        for hunter in ["minecraft:husk", "minecraft:skeleton", "minecraft:pillager"] {
            let hunter = api.spawn_entity(kind(hunter)?, at)?;
            api.set_entity_target(hunter, prey)?;
            assert_eq!(api.entity_target(hunter)?.map(|t| t.entity), Some(cow));
            api.clear_entity_target(hunter)?;
            assert!(api.entity_target(hunter)?.is_none());
        }
        let villager = api.spawn_entity(kind("minecraft:villager")?, at)?;
        assert_eq!(
            api.set_entity_target(villager, prey),
            Err(Status::UNAVAILABLE)
        );

        // 箱船里的格也读写得到。 / Chest boat slots work too.
        let boat = DataTarget::entity(api.spawn_entity(kind("minecraft:oak_chest_boat")?, at)?);
        api.write_slot(boat, 3, api.new_item(item("minecraft:bread")?, 7)?)?;
        assert_eq!(api.copy_slot(boat, 3)?.info(api)?.count, 7);
        Ok(())
    }
}
impl Plugin for Reach {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("reach", 0, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_command(&self, player: u64, _: &str, _: u64) -> Result<(), Status> {
        self.try_all(player)?;
        self.0.message(player, "reached")
    }
}
bamboo_plugin::export_plugin!(Reach, static_when = test);

#[test]
fn calls_reach_players_and_mobs_alike() {
    let root = tempfile::tempdir().unwrap();
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        let mut b = World::builder().mode(mode);
        unsafe { b.register("reach", root.path(), bamboo_plugin_v1) };
        let mut w = b.build().unwrap();
        let player = w.join("Alex").unwrap();
        w.tick(3);
        w.take_output(player);
        assert!(w.command(player, "reach"));
        w.tick(3);
        let told = w.take_output(player);
        let done = told.iter().any(
            |o| matches!(o, Output::SystemMessage { text, .. } if text.literal() == Some("reached")),
        );
        assert!(done, "{told:?}");
        w.tick(5);
    }
}
