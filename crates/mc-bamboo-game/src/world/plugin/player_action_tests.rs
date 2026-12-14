use super::super::tests::Harness;
use crate::{player_hurt, player_weapon};
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{GameMode, HumanoidArm, PlayRequest},
};
use std::sync::Mutex;

struct Actions;
static CALLS: Mutex<Vec<u16>> = Mutex::new(Vec::new());
impl Plugin for Actions {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [
            abi::PLAYER_CHANGED_MAIN_HAND,
            abi::PLAYER_READY_ARROW,
            abi::PLAYER_VELOCITY,
            abi::PLAYER_FLOWER_POT_MANIPULATE,
        ] {
            reg.event(kind, abi::NORMAL, false, kind.into())?;
        }
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, kind: u64) -> Result<(), Status> {
        let status = match event.data {
            EventData::PlayerChangedMainHand(e) => {
                assert_eq!((e.previous, e.current), (0, 1));
                Status::INVALID
            }
            EventData::PlayerReadyArrow(e) => {
                assert!([items::BOW, items::CROSSBOW].contains(&e.weapon));
                assert_eq!((e.hand, e.ammo, e.count), (0, items::ARROW, 3));
                Status::OK
            }
            EventData::PlayerVelocity(e) => {
                assert_eq!((e.x, e.y, e.z), (0.5, 0.25, -1.));
                Status::OK
            }
            EventData::PlayerFlowerPotManipulate(e) => {
                let (a, b) = (
                    u64::from(blocks::FLOWER_POT),
                    u64::from(blocks::POTTED_POPPY),
                );
                assert_eq!(
                    (e.previous, e.current),
                    if e.planting == 1 { (a, b) } else { (b, a) }
                );
                Status::OK
            }
            _ => panic!(),
        };
        assert_eq!(event.set_cancelled(true), status);
        CALLS.lock().unwrap().push(kind as u16);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Actions, static_when = test);

#[test]
fn player_actions_notify_once_and_reject_ammo_motion_and_both_pot_changes() {
    let mut h = Harness::new(2);
    let c = h.join_and_settle("Hazel");
    let id = c.id;
    super::install_fixture(&mut h, bamboo_plugin_v1);
    let mut next = h.player(&c).client.clone();
    assert_eq!(next.main_hand, HumanoidArm::Left);
    next.main_hand = HumanoidArm::Right;
    for _ in 0..2 {
        h.request(&c, PlayRequest::ClientInformation(next.clone()));
    }
    h.tick();
    assert_eq!(h.player(&c).client, next);
    let r = h.region();
    let p = r.players.get_mut(&id).unwrap();
    p.game_mode = GameMode::Survival;
    p.motion.delta = Vec3::default();
    p.inventory.slots[45] = ItemStack::new(items::ARROW, 3);
    for weapon in [items::BOW, items::CROSSBOW] {
        let stack = ItemStack::new(weapon, 1);
        r.players.get_mut(&id).unwrap().inventory.slots[36] = stack.clone();
        assert!(player_weapon::start(r, id, Hand::Main));
        for _ in 0..25 {
            player_weapon::tick(r);
        }
        let before = CALLS.lock().unwrap().len();
        player_weapon::tick(r);
        assert_eq!(
            CALLS.lock().unwrap().len(),
            before + usize::from(weapon == items::CROSSBOW)
        );
        player_weapon::release(r, id);
        assert_eq!(r.players[&id].inventory.slots[36], stack);
        assert_eq!(r.players[&id].inventory.slots[45].count, 3);
        assert_eq!(r.entities.iter().count(), 0);
    }
    assert_eq!(
        player_hurt::push_player(&mut r.hurt_parts(), id, Vec3::new(0.5, 0.25, -1.)),
        None
    );
    assert_eq!(r.players[&id].motion.delta, Vec3::default());
    let feet = BlockPos::containing(h.player(&c).position());
    let pos = BlockPos::new(feet.x + 2, feet.y - 1, feet.z);
    for (state, stack) in [
        (blocks::FLOWER_POT, ItemStack::new(items::POPPY, 2)),
        (blocks::POTTED_POPPY, ItemStack::empty()),
    ] {
        h.set_block(pos, state);
        h.region().players.get_mut(&id).unwrap().inventory.slots[36] = stack.clone();
        h.request(
            &c,
            PlayRequest::UseItemOn {
                hand: Hand::Main,
                pos,
                face: Direction::Up,
                cursor: (0.5, 1., 0.5),
                inside: false,
                world_border_hit: false,
                sequence: 1,
            },
        );
        h.tick();
        assert_eq!(h.region().chunks.block(pos), Some(state));
        assert_eq!(h.player(&c).inventory.slots[36], stack);
    }
    assert_eq!(*CALLS.lock().unwrap(), [177, 178, 178, 178, 179, 180, 180]);
}
