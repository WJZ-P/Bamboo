use super::super::tests::Harness;
use crate::{interaction, player_armor, player_glide, player_shield};
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::{
    World,
    durability::{damage_of, set_damage_value},
    entity::{
        Entity,
        mob::{DamageKind, DamageSource, MobType},
    },
};
use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{EquipmentSlot as Slot, GameMode},
};
use std::{path::Path, sync::Mutex};

struct Repair(Api);
static SEEN: Mutex<Vec<(u8, i32, i32)>> = Mutex::new(Vec::new());

impl Plugin for Repair {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::PLAYER_ITEM_DAMAGE, abi::NORMAL, false, 0)?;
        reg.event(abi::PLAYER_ITEM_BREAK, abi::NORMAL, false, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        match event.data {
            EventData::PlayerItemDamage(e) => {
                assert_eq!(self.0.event_amount()?, e.original);
                SEEN.lock().unwrap().push((e.hand, e.item, e.original));
                match e.item {
                    items::IRON_HELMET | items::TRIDENT => self.0.set_event_amount(i32::MAX)?,
                    items::IRON_LEGGINGS | items::SHIELD => self.0.set_event_amount(1)?,
                    _ => assert_eq!(event.set_cancelled(true), Status::OK),
                }
            }
            EventData::PlayerItemBreak(e) => {
                assert_eq!(event.set_cancelled(true), Status::INVALID);
                SEEN.lock().unwrap().push((e.hand, e.item, 0));
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Repair, static_when = test);

#[test]
fn durability_listeners_cover_equipment_and_held_tools_once_per_use() {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let client = h.join_and_settle("Smith");
    let id = client.id;
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("repair", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let r = h.region();
    let p = r.players.get_mut(&id).unwrap();
    p.game_mode = GameMode::Survival;
    let pos = p.position();
    for (slot, item) in [
        (Slot::Feet, items::IRON_BOOTS),
        (Slot::Legs, items::IRON_LEGGINGS),
        (Slot::Chest, items::IRON_CHESTPLATE),
        (Slot::Head, items::IRON_HELMET),
        (Slot::OffHand, items::SHIELD),
    ] {
        *p.inventory.equipment_mut(slot).unwrap() = ItemStack::new(item, 1);
    }
    set_damage_value(p.inventory.equipment_mut(Slot::Head).unwrap(), 1);
    let mut arrow = DamageSource::environment(DamageKind::Arrow);
    arrow.position = Some(pos.add(Vec3::new(0.0, 0.0, 2.0)));
    player_armor::hurt_equipment(&mut r.hurt_parts(), id, &arrow, 12.0, 0.0);
    player_armor::hurt_slot_by_effect(&mut r.hurt_parts(), id, Slot::Chest, 2);
    let p = r.players.get_mut(&id).unwrap();
    let worn = |s| damage_of(p.inventory.equipment(s).unwrap());
    assert_eq!(worn(Slot::Feet), Some(0));
    assert_eq!(worn(Slot::Legs), Some(1));
    assert_eq!(worn(Slot::Chest), Some(0));
    assert!(p.inventory.equipment(Slot::Head).unwrap().is_empty());
    assert_eq!(
        std::mem::take(&mut *SEEN.lock().unwrap()),
        [
            (abi::WEAR_FEET, items::IRON_BOOTS, 3),
            (abi::WEAR_LEGS, items::IRON_LEGGINGS, 3),
            (abi::WEAR_CHEST, items::IRON_CHESTPLATE, 3),
            (abi::WEAR_HEAD, items::IRON_HELMET, 3),
            (abi::WEAR_HEAD, items::IRON_HELMET, 0),
            (abi::WEAR_CHEST, items::IRON_CHESTPLATE, 2),
        ]
    );

    p.head_yaw = 0.0;
    assert!(player_shield::start(r, id, Hand::Off));
    r.players
        .get_mut(&id)
        .unwrap()
        .weapon_use
        .as_mut()
        .unwrap()
        .remaining = 72_000 - 5;
    assert_eq!(
        player_shield::apply_item_blocking(&mut r.hurt_parts(), id, &arrow, 3.0).blocked,
        3.0
    );
    let p = r.players.get_mut(&id).unwrap();
    assert_eq!(damage_of(p.inventory.held(Hand::Off)), Some(1));
    p.weapon_use = None;
    *p.inventory.equipment_mut(Slot::Chest).unwrap() = ItemStack::new(items::ELYTRA, 1);
    p.on_ground = false;
    p.sync.flying = false;
    p.sync.set_fall_flying(true);
    p.fall_fly_ticks = 19;
    player_glide::tick(r);
    let p = r.players.get_mut(&id).unwrap();
    assert_eq!(
        damage_of(p.inventory.equipment(Slot::Chest).unwrap()),
        Some(0)
    );
    p.sync.set_fall_flying(false);
    assert_eq!(
        std::mem::take(&mut *SEEN.lock().unwrap()),
        [
            (abi::WEAR_OFF_HAND, items::SHIELD, 4),
            (abi::WEAR_CHEST, items::ELYTRA, 1),
        ]
    );

    let slot = p.inventory.hand_slot(Hand::Main);
    for (kind, tool) in [
        (MobType::Sheep, items::SHEARS),
        (MobType::Armadillo, items::BRUSH),
    ] {
        r.players.get_mut(&id).unwrap().inventory.slots[slot] = ItemStack::new(tool, 1);
        let uid = r
            .entities
            .spawn(Entity::by_mob_type(kind, pos.add(Vec3::new(1.0, 0.0, 0.0))));
        interaction::on_interact_entity(r, id, uid, Hand::Main, false);
        assert_eq!(
            damage_of(r.players[&id].inventory.held(Hand::Main)),
            Some(0)
        );
    }
    let at = BlockPos::containing(pos).east().east().below();
    r.chunks.set_block(at, blocks::STONE);
    r.players.get_mut(&id).unwrap().inventory.slots[slot] =
        ItemStack::new(items::FLINT_AND_STEEL, 1);
    interaction::on_use_item_on(
        r,
        id,
        interaction::UseItemOn {
            hand: Hand::Main,
            pos: at,
            face: Direction::Up,
            cursor: (0.5, 1.0, 0.5),
            inside: false,
            sequence: 1,
        },
    );
    assert_eq!(r.chunks.block(at.above()), Some(blocks::FIRE));
    assert_eq!(
        damage_of(r.players[&id].inventory.held(Hand::Main)),
        Some(0)
    );

    r.players.get_mut(&id).unwrap().inventory.slots[slot] = ItemStack::new(items::FISHING_ROD, 1);
    assert!(crate::player_fishing::use_rod(r, id, Hand::Main));
    let uid = r.players[&id].fishing.unwrap();
    let mut row = r.entities.take(uid).unwrap();
    row.on_ground = true;
    r.entities.put(row);
    assert!(crate::player_fishing::use_rod(r, id, Hand::Main));
    assert_eq!(
        damage_of(r.players[&id].inventory.held(Hand::Main)),
        Some(0)
    );

    r.players.get_mut(&id).unwrap().inventory.slots[slot] = ItemStack::new(items::TRIDENT, 1);
    crate::durability::run(r, id, Hand::Main, |region| {
        let (mut level, ticks) = region.block_level();
        let world = World::new(&mut level, ticks);
        mc_bamboo_blocks::durability::hurt_hand_without_breaking(&world, Hand::Main, 1);
    });
    assert_eq!(
        damage_of(r.players[&id].inventory.held(Hand::Main)),
        Some(249)
    );
    assert_eq!(
        *SEEN.lock().unwrap(),
        [
            (abi::WEAR_MAIN_HAND, items::SHEARS, 1),
            (abi::WEAR_MAIN_HAND, items::BRUSH, 16),
            (abi::WEAR_MAIN_HAND, items::FLINT_AND_STEEL, 1),
            (abi::WEAR_MAIN_HAND, items::FISHING_ROD, 2),
            (abi::WEAR_MAIN_HAND, items::TRIDENT, 1),
        ]
    );
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
