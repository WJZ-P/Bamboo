use super::super::tests::{Client, Harness};
use super::*;
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::{
    BlockPos, Direction, Hand, Vec3,
    sign::{SignContent, SignTextSlot},
};
use mc_bamboo_data::{blocks, items, packets::play::clientbound};
use mc_bamboo_protocol::{item::ItemStack, packet::play::GameMode};
use std::sync::Mutex;

struct Listener(Api);
static SEEN: Mutex<Vec<(u16, BlockPos, i32)>> = Mutex::new(Vec::new());

fn pos(p: abi::BlockPos) -> BlockPos {
    BlockPos::new(p.x, p.y, p.z)
}

impl Plugin for Listener {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in abi::BUCKET_FILL..=abi::SIGN_EDIT {
            reg.event(kind, abi::NORMAL, false, u64::from(kind))?;
        }
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, cookie: u64) -> Result<(), Status> {
        let at = match event.data {
            EventData::UseBlock(e) => {
                assert_eq!(e.face, Direction::Up as u8);
                let previous = self.0.inventory_slot(e.player, 40)?;
                assert_eq!((previous.id, previous.count), (items::DIRT, 2));
                assert_eq!(
                    self.0.inventory_slot(e.player, 41).err(),
                    Some(Status::INVALID)
                );
                assert_eq!(
                    self.0
                        .set_inventory_slot(
                            e.player,
                            40,
                            abi::Item {
                                id: items::DIRT,
                                count: 65
                            }
                        )
                        .err(),
                    Some(Status::INVALID)
                );
                self.0.set_inventory_slot(
                    e.player,
                    40,
                    abi::Item {
                        id: items::DIRT,
                        count: 1,
                    },
                )?;
                (pos(e.pos), e.item)
            }
            EventData::UseAir(e) => {
                assert_eq!(e.hand, Hand::Off as u8);
                SEEN.lock()
                    .unwrap()
                    .push((cookie as u16, pos(e.pos), e.item));
                event.set_cancelled(e.item == items::DIRT);
                return Ok(());
            }
            EventData::BucketFill(e) => {
                assert_eq!(
                    self.0.inventory_slot(e.player, 40).err(),
                    Some(Status::UNAVAILABLE)
                );
                assert_eq!(
                    self.0
                        .set_inventory_slot(e.player, 40, abi::Item::default())
                        .err(),
                    Some(Status::UNAVAILABLE)
                );
                assert_eq!(
                    (e.previous, e.proposed),
                    (u64::from(blocks::WATER), u64::from(blocks::AIR))
                );
                (pos(e.pos), e.item)
            }
            EventData::BucketEmpty(e) => {
                assert_eq!(
                    (e.previous, e.proposed),
                    (u64::from(blocks::AIR), u64::from(blocks::WATER))
                );
                (pos(e.pos), e.item)
            }
            EventData::UseEntity(e) => {
                assert_eq!(e.hand, Hand::Off as u8);
                assert_eq!(e.item, items::WHEAT);
                (pos(e.pos), e.entity)
            }
            EventData::SignEdit(_, p, side, lines) => {
                assert_eq!(side, SignTextSlot::Front as u8);
                assert_eq!(lines, ["one", "two", "three", "four"]);
                (pos(p), 0)
            }
            _ => return Err(Status::INVALID),
        };
        SEEN.lock().unwrap().push((cookie as u16, at.0, at.1));
        event.set_cancelled(true);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Listener, static_when = test);

fn equip(h: &mut Harness, c: &Client, item: i32) {
    let p = h.player_region(c).players.get_mut(&c.id).unwrap();
    let slot = p.inventory.hand_slot(Hand::Off);
    p.inventory.slots[slot] = ItemStack::new(item, if item == items::DIRT { 2 } else { 1 });
}

fn use_air(h: &mut Harness, c: &Client, sequence: i32) {
    h.request(
        c,
        PlayRequest::UseItem {
            hand: Hand::Off,
            sequence,
            yaw: 0.0,
            pitch: 90.0,
        },
    );
    h.tick();
    assert!(
        c.take_frames()
            .iter()
            .any(|f| f.id == clientbound::BLOCK_CHANGED_ACK && f.body == [sequence as u8])
    );
}

fn interaction_scene(threads: usize) {
    let mut h = Harness::new_islands(2, threads);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("listener", std::path::Path::new("."), bamboo_plugin_v1())
            .unwrap();
    }
    h.world.install_plugins(loader.freeze().unwrap(), true);
    let c = h.join_and_settle("Guest");
    let remote = h.join_and_settle("Remote");
    h.move_to(&remote, 408.5, 8.5);
    h.receive_all_chunks(&remote);
    assert_ne!(
        h.world.islands.island_of_player(c.id),
        h.world.islands.island_of_player(remote.id)
    );
    h.player_region(&c)
        .players
        .get_mut(&c.id)
        .unwrap()
        .game_mode = GameMode::Survival;
    let feet = BlockPos::containing(h.player(&c).position());
    let base = feet.offset(1, -1, 0);
    h.player_region(&c).chunks.set_block(base, blocks::STONE);
    equip(&mut h, &c, items::DIRT);
    c.take_frames();
    h.request(
        &c,
        PlayRequest::UseItemOn {
            hand: Hand::Off,
            pos: base,
            face: Direction::Up,
            cursor: (0.5, 1.0, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 1,
        },
    );
    h.tick();
    assert_eq!(
        h.player_region(&c).chunks.block(base.above()),
        Some(blocks::AIR)
    );
    let frames = c.take_frames();
    assert!(
        frames
            .iter()
            .any(|f| f.id == clientbound::CONTAINER_SET_SLOT)
    );
    assert!(
        frames
            .iter()
            .any(|f| f.id == clientbound::BLOCK_CHANGED_ACK && f.body == [1])
    );
    assert_eq!(h.player(&c).inventory.held(Hand::Off).count, 1);
    use_air(&mut h, &c, 2);
    let water = feet.offset(0, -2, 0);
    h.player_region(&c).chunks.set_block(water, blocks::WATER);
    h.player_region(&c)
        .chunks
        .set_block(water.above(), blocks::AIR);
    equip(&mut h, &c, items::BUCKET);
    use_air(&mut h, &c, 3);
    assert_eq!(h.player_region(&c).chunks.block(water), Some(blocks::WATER));
    assert_eq!(h.player(&c).inventory.held(Hand::Off).item, items::BUCKET);
    h.player_region(&c).chunks.set_block(water, blocks::STONE);
    equip(&mut h, &c, items::WATER_BUCKET);
    use_air(&mut h, &c, 4);
    assert_eq!(
        h.player_region(&c).chunks.block(water.above()),
        Some(blocks::AIR)
    );
    assert_eq!(
        h.player(&c).inventory.held(Hand::Off).item,
        items::WATER_BUCKET
    );
    equip(&mut h, &c, items::WHEAT);
    let cow_pos = h.player(&c).position().add(Vec3::new(1.0, 0.0, 0.0));
    let cow = {
        let (mut level, ticks) = h.player_region(&c).block_level();
        mc_bamboo_blocks::World::new(&mut level, ticks).spawn_entity(Entity::cow(cow_pos))
    };
    h.request(
        &c,
        PlayRequest::Interact {
            entity_id: cow,
            hand: Hand::Off,
            location: Vec3::default(),
            using_secondary_action: false,
        },
    );
    h.tick();
    assert_eq!(h.player(&c).inventory.held(Hand::Off).item, items::WHEAT);
    let sign = base.above();
    let r = h.player_region(&c);
    r.chunks.set_block(sign, blocks::OAK_SIGN);
    let mut content = SignContent::BLANK;
    content.editor = Some(*c.uuid.as_bytes());
    content.front.messages[0] = mc_bamboo_nbt::Tag::String("original".to_owned());
    assert!(r.chunks.set_sign(sign, content));
    h.request(
        &c,
        PlayRequest::SignUpdate {
            pos: sign,
            lines: ["one", "two", "three", "four"].map(str::to_owned),
            slot: SignTextSlot::Front,
        },
    );
    h.tick();
    let content = h.player_region(&c).chunks.sign(sign).unwrap();
    assert_eq!(content.editor, None);
    assert_eq!(
        content.front.messages[0],
        mc_bamboo_nbt::Tag::String("original".to_owned())
    );
    assert_eq!(
        std::mem::take(&mut *SEEN.lock().unwrap()),
        [
            (abi::USE_BLOCK, base, items::DIRT),
            (abi::USE_AIR, feet, items::DIRT),
            (abi::USE_AIR, feet, items::BUCKET),
            (abi::BUCKET_FILL, water, items::BUCKET),
            (abi::USE_AIR, feet, items::WATER_BUCKET),
            (abi::BUCKET_EMPTY, water.above(), items::WATER_BUCKET),
            (abi::USE_ENTITY, BlockPos::containing(cow_pos), cow),
            (abi::SIGN_EDIT, sign, 0),
        ]
    );
    h.shut_down();
}

#[test]
fn vetoes_interaction_before_world_or_inventory_changes() {
    interaction_scene(0);
    interaction_scene(2);
}
