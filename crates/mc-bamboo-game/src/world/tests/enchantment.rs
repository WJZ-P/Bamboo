use mc_bamboo_data::{items, registries::menu};
use mc_bamboo_protocol::packet::play::{ContainerInput, GameMode, HashedStack};

use super::*;
use crate::{
    inventory::HOTBAR_START,
    menu::replay::{Replay, ReplayShape, ReplayWorld},
};

const TABLE: BlockPos = BlockPos::new(8, -60, 10);
const SEED: i32 = 123_456;
const DIAMOND_SWORD: (i32, i32) = (items::DIAMOND_SWORD, 1);
const LAPIS: (i32, i32) = (items::LAPIS_LAZULI, 5);

struct EnchantmentClient {
    client: Client,
    container: i32,
    state: i32,
    data: [i16; 10],
    input: [Vec<u8>; 2],
}

impl EnchantmentClient {
    fn receive_changes(&mut self) {
        for frame in self.client.take_frames() {
            let mut reader = Reader::new(&frame.body);
            match frame.id {
                clientbound::CONTAINER_SET_DATA => {
                    assert_eq!(reader.varint().unwrap(), self.container);
                    let index = reader.i16().unwrap() as usize;
                    self.data[index] = reader.i16().unwrap();
                    reader.finish().unwrap();
                }
                clientbound::CONTAINER_SET_SLOT => {
                    assert_eq!(reader.varint().unwrap(), self.container);
                    self.state = reader.varint().unwrap();
                    let slot = reader.i16().unwrap() as usize;
                    if let Some(input) = self.input.get_mut(slot) {
                        *input = reader.rest().to_vec();
                    }
                }
                _ => {}
            }
        }
    }

    fn press_button(&mut self, harness: &mut Harness, button_id: i32) {
        harness.request(
            &self.client,
            PlayRequest::ContainerButtonClick {
                container_id: self.container,
                button_id,
            },
        );
        harness.tick();
        self.receive_changes();
    }

    fn quick_move(&mut self, harness: &mut Harness, slot: i16) {
        harness.request(
            &self.client,
            PlayRequest::ContainerClick {
                container_id: self.container,
                state_id: self.state,
                slot,
                button: 0,
                input: ContainerInput::QuickMove,
                changed_slots: Default::default(),
                carried: HashedStack::Empty,
            },
        );
        harness.tick();
        self.receive_changes();
    }
}

fn open_enchantment_table() -> (Harness, EnchantmentClient) {
    let mut harness = Harness::new_one_island(2);
    let client = harness.join_and_settle("Enchanter");
    harness.ensure_loaded(&[ChunkPos::new(0, 0)]);
    let region = harness.player_region(&client);
    let player = region.players.get_mut(&client.id).unwrap();
    player.game_mode = GameMode::Survival;
    player.experience.level = 30;
    player.enchantment_seed = SEED;
    player.inventory.slots[HOTBAR_START] = ItemStack::new(DIAMOND_SWORD.0, DIAMOND_SWORD.1);
    player.inventory.slots[HOTBAR_START + 1] = ItemStack::new(LAPIS.0, LAPIS.1);
    assert!(region.chunks.set_block(TABLE, blocks::ENCHANTING_TABLE));
    for dx in -2i32..=2 {
        for dz in -2i32..=2 {
            if (dx.abs() == 2 || dz.abs() == 2) && (dx, dz) != (-2, -2) {
                let dy = i32::from(dz < 0);
                assert!(
                    region
                        .chunks
                        .set_block(TABLE.offset(dx, dy, dz), blocks::BOOKSHELF)
                );
            }
        }
    }
    harness.request(
        &client,
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos: TABLE,
            face: Direction::Up,
            cursor: (0.5, 0.75, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 1,
        },
    );
    harness.tick();
    let frames = client.take_frames();
    let mut open = Reader::new(&frames_with_id(&frames, clientbound::OPEN_SCREEN)[0].body);
    let container = open.varint().unwrap();
    assert_eq!(open.varint().unwrap(), menu::ENCHANTMENT);
    let mut content =
        Reader::new(&frames_with_id(&frames, clientbound::CONTAINER_SET_CONTENT)[0].body);
    assert_eq!(content.varint().unwrap(), container);
    let state = content.varint().unwrap();
    let mut data = [0; 10];
    for frame in frames_with_id(&frames, clientbound::CONTAINER_SET_DATA) {
        let mut reader = Reader::new(&frame.body);
        assert_eq!(reader.varint().unwrap(), container);
        let index = reader.i16().unwrap() as usize;
        data[index] = reader.i16().unwrap();
        reader.finish().unwrap();
    }
    assert_eq!(data, [0, 0, 0, SEED as i16, -1, -1, -1, -1, -1, -1]);
    let client = EnchantmentClient {
        client,
        container,
        state,
        data,
        input: [Vec::new(), Vec::new()],
    };
    (harness, client)
}

fn fixed_offers(bookshelves: i32) -> Replay {
    Replay::workstation(
        ReplayShape::Enchantment,
        &[DIAMOND_SWORD, LAPIS],
        &[],
        &[],
        false,
        ReplayWorld {
            seed: SEED,
            fixed: true,
            bookshelves,
            experience_level: 30,
            ..ReplayWorld::default()
        },
    )
}

fn wire_data(data: &[i32]) -> Vec<i16> {
    data.iter().map(|&value| value as i16).collect()
}

#[test]
fn real_enchantment_sends_offers_and_charges_for_the_selected_one() {
    let (mut harness, mut menu) = open_enchantment_table();
    menu.quick_move(&mut harness, 29);
    menu.quick_move(&mut harness, 30);

    let mut replay = fixed_offers(15);
    let offers = replay.open();
    assert_eq!(offers.data[2], 30);
    assert_eq!(menu.data.as_slice(), wire_data(&offers.data));

    menu.press_button(&mut harness, 2);
    let player = harness.player(&menu.client);
    assert_eq!(player.experience.level, 27);
    assert_ne!(player.enchantment_seed, SEED);

    let expected = replay.button(2);
    assert_ne!(expected.slots[0], offers.slots[0]);
    assert_eq!(expected.slots[1], ItemStack::new(items::LAPIS_LAZULI, 2));
    for (wire_slot, stack) in menu.input.iter().zip(&expected.slots[..2]) {
        let mut expected_bytes = Vec::new();
        stack.write(&mut expected_bytes);
        assert_eq!(*wire_slot, expected_bytes);
    }
    let mut data = wire_data(&expected.data);
    data[3] = player.enchantment_seed as i16;
    assert_eq!(menu.data.as_slice(), data);
}

#[test]
fn real_enchantment_recounts_bookshelves_when_lapis_changes() {
    let (mut harness, mut menu) = open_enchantment_table();
    menu.quick_move(&mut harness, 29);
    assert_eq!(
        menu.data.as_slice(),
        wire_data(&fixed_offers(15).open().data)
    );

    let gap = TABLE.offset(1, 0, 1);
    assert!(
        harness
            .player_region(&menu.client)
            .chunks
            .set_block(gap, blocks::GLASS)
    );
    menu.quick_move(&mut harness, 30);
    let blocked = fixed_offers(14).open().data;
    assert!(blocked[2] < 30);
    assert_eq!(menu.data.as_slice(), wire_data(&blocked));

    assert!(
        harness
            .player_region(&menu.client)
            .chunks
            .set_block(gap, blocks::SHORT_GRASS)
    );
    menu.quick_move(&mut harness, 1);
    assert_eq!(
        menu.data.as_slice(),
        wire_data(&fixed_offers(15).open().data)
    );
}

#[test]
fn real_enchantment_button_checks_the_players_current_game_mode() {
    let (mut harness, mut menu) = open_enchantment_table();
    menu.quick_move(&mut harness, 29);
    assert_eq!(menu.data[2], 30);
    menu.press_button(&mut harness, 2);
    assert_eq!(harness.player(&menu.client).enchantment_seed, SEED);
    assert_eq!(harness.player(&menu.client).experience.level, 30);

    let player = harness
        .player_region(&menu.client)
        .players
        .get_mut(&menu.client.id)
        .unwrap();
    player.game_mode = GameMode::Creative;
    player.experience.level = 0;
    menu.press_button(&mut harness, 2);
    assert_ne!(harness.player(&menu.client).enchantment_seed, SEED);
    assert_eq!(menu.data[..3], [0, 0, 0]);
}
