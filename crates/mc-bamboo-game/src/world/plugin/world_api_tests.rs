use super::super::tests::{Client, Harness};
use super::*;
use bamboo_plugin::{Api, DataTarget, Plugin, Registrar, Status, abi};
use mc_bamboo_core::{BlockPos, Direction, Hand};
use mc_bamboo_data::{
    blocks, items, packets::play::clientbound, registries::data_component_type as kinds,
};
use mc_bamboo_nbt::{Accounter, Reader, Tag};
use mc_bamboo_protocol::{codec::Reader as PacketReader, item::ItemStack};
use std::sync::Mutex;

use crate::inventory::HOTBAR_START;

const CHEST: abi::BlockPos = abi::BlockPos { x: 8, y: -56, z: 8 };
const FURNACE: abi::BlockPos = abi::BlockPos { x: 9, ..CHEST };
const BREWING: abi::BlockPos = abi::BlockPos { x: 10, ..CHEST };
const REMOTE: abi::BlockPos = abi::BlockPos { x: 408, ..CHEST };
const ITEM_CHEST: BlockPos = BlockPos::new(9, -60, 8);
const ITEM_TARGET: DataTarget = DataTarget {
    owner: 0,
    pos: abi::BlockPos {
        x: ITEM_CHEST.x,
        y: ITEM_CHEST.y,
        z: ITEM_CHEST.z,
    },
    kind: abi::DATA_BLOCK_ENTITY,
};
static SCENES: Mutex<()> = Mutex::new(());

struct WorldApi(Api);

impl Plugin for WorldApi {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("worldapi", 0, 0)?;
        reg.command("copycontainer", 0, 1)?;
        reg.command("writecontainer", 0, 2)?;
        Ok(Self(reg.api()))
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }

    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_command(&self, player: u64, _: &str, action: u64) -> Result<(), Status> {
        if action == 1 {
            return self.copy_item(player);
        }
        if action == 2 {
            return self.write_item(player);
        }
        let uuid = self.0.player(player)?.uuid;
        self.check_foreign();
        self.0.run_on_player(uuid, 1, 0)
    }

    fn on_task(&self, player: u64, _: u64) -> Result<(), Status> {
        let api = self.0;
        self.check_foreign();
        assert_eq!(api.read_block_entity(1, CHEST), Err(Status::NOT_OWNED));
        assert_eq!(api.read_block_entity(0, CHEST), Err(Status::NOT_FOUND));
        assert_eq!(
            api.container_slot(0, CHEST, 0).err(),
            Some(Status::NOT_FOUND)
        );

        api.write_block(0, CHEST, u64::from(blocks::CHEST))?;
        api.write_block(0, FURNACE, u64::from(blocks::FURNACE))?;
        api.write_block(0, BREWING, u64::from(blocks::BREWING_STAND))?;
        assert_eq!(
            api.heightmap(0, CHEST.x, CHEST.z, abi::HEIGHT_WORLD_SURFACE)?,
            CHEST.y + 1
        );
        assert_eq!(
            api.heightmap(0, CHEST.x, CHEST.z, u8::MAX),
            Err(Status::INVALID)
        );
        let above = abi::BlockPos {
            y: CHEST.y + 3,
            ..CHEST
        };
        api.write_block(0, above, u64::from(blocks::OAK_LEAVES))?;
        assert_eq!(
            api.heightmap(0, CHEST.x, CHEST.z, abi::HEIGHT_MOTION_BLOCKING)?,
            above.y + 1
        );
        assert_eq!(
            api.heightmap(0, CHEST.x, CHEST.z, abi::HEIGHT_MOTION_BLOCKING_NO_LEAVES)?,
            CHEST.y + 1
        );

        assert_eq!(
            api.biome(0, CHEST)?,
            mc_bamboo_data::registries::biome::PLAINS as u32
        );
        assert_eq!(
            api.biome(
                0,
                abi::BlockPos {
                    x: i32::MIN,
                    ..CHEST
                }
            ),
            Err(Status::NOT_OWNED)
        );

        let mut nbt = Vec::new();
        let label = "世界".repeat(120);
        Tag::Compound(vec![
            ("id".into(), Tag::String("minecraft:furnace".into())),
            ("x".into(), Tag::Int(100_000)),
            ("plugin_fixture".into(), Tag::String(label.clone())),
        ])
        .write_network(&mut nbt);
        api.write_block_entity(0, CHEST, &nbt)?;
        let actual = api.read_block_entity(0, CHEST)?;
        let mut reader = Reader::new(&actual, Accounter::default_quota());
        let entries = reader.compound().expect("方块实体是一个复合标签");
        assert_eq!(actual.len(), reader.read());
        assert!(entries.contains(&("id".into(), Tag::String("minecraft:chest".into()))));
        assert!(entries.contains(&("x".into(), Tag::Int(CHEST.x))));
        assert!(entries.contains(&("plugin_fixture".into(), Tag::String(label))));
        nbt.push(0);
        assert_eq!(api.write_block_entity(0, CHEST, &nbt), Err(Status::INVALID));
        assert_eq!(api.read_block_entity(0, CHEST)?, actual);

        for (pos, slot, id, count) in [
            (CHEST, 26, items::DIAMOND, 3),
            (FURNACE, 0, items::RAW_IRON, 7),
            (BREWING, 4, items::BLAZE_POWDER, 11),
        ] {
            assert_eq!(api.container_slot(0, pos, slot)?.count, 0);
            api.set_container_slot(0, pos, slot, abi::Item { id, count })?;
            let actual = api.container_slot(0, pos, slot)?;
            assert_eq!((actual.id, actual.count), (id, count));
            assert_eq!(
                api.set_container_slot(
                    0,
                    pos,
                    slot,
                    abi::Item {
                        id,
                        count: i32::MAX
                    }
                ),
                Err(Status::INVALID)
            );
            assert_eq!(api.container_slot(0, pos, slot)?.count, count);
        }
        assert_eq!(
            api.container_slot(0, CHEST, 27).err(),
            Some(Status::INVALID)
        );
        api.set_container_slot(0, CHEST, 26, abi::Item::default())?;
        assert_eq!(api.container_slot(0, CHEST, 26)?.count, 0);
        let shelf = abi::BlockPos { x: 11, ..CHEST };
        api.write_block(0, shelf, u64::from(blocks::CHISELED_BOOKSHELF))?;
        assert_eq!(
            api.set_container_slot(
                0,
                shelf,
                0,
                abi::Item {
                    id: items::BOOK,
                    count: 2
                }
            ),
            Err(Status::INVALID)
        );
        api.set_container_slot(
            0,
            shelf,
            0,
            abi::Item {
                id: items::BOOK,
                count: 1,
            },
        )?;
        assert_eq!(api.container_slot(0, shelf, 0)?.id, items::BOOK);
        api.set_container_slot(0, shelf, 0, abi::Item::default())?;
        assert_eq!(api.container_slot(0, shelf, 0)?.count, 0);
        api.message(player, "world services verified")
    }
}

impl WorldApi {
    fn copy_item(&self, player: u64) -> Result<(), Status> {
        let api = self.0;
        assert_eq!(
            api.copy_slot(DataTarget::block_entity(0, REMOTE), 0).err(),
            Some(Status::NOT_OWNED)
        );
        assert_eq!(api.copy_slot(ITEM_TARGET, 27).err(), Some(Status::INVALID));
        let copy = api.copy_slot(ITEM_TARGET, 0)?;
        assert_eq!(copy.info(api)?.id, items::DIAMOND);
        assert_eq!(copy.info(api)?.count, 3);
        assert_eq!(copy.custom_data(api)?, plugin_fields());
        copy.set_count(api, 2)?;
        let original = api.copy_slot(ITEM_TARGET, 0)?;
        assert_eq!(original.info(api)?.count, 3);
        assert_eq!(original.custom_data(api)?, plugin_fields());
        api.message(player, "container item copied")
    }

    fn write_item(&self, player: u64) -> Result<(), Status> {
        let api = self.0;
        let source = api.copy_slot(DataTarget::player(player), 0)?;
        assert_eq!(source.custom_data(api)?, plugin_fields());
        assert_eq!(
            api.write_slot(DataTarget::block_entity(0, REMOTE), 0, source),
            Err(Status::NOT_OWNED)
        );
        assert_eq!(
            api.write_slot(ITEM_TARGET, 27, source),
            Err(Status::INVALID)
        );
        api.write_slot(ITEM_TARGET, 0, source)?;
        source.set_count(api, 2)?;
        api.message(player, "container item written")
    }

    fn check_foreign(&self) {
        let api = self.0;
        assert_eq!(api.read_block_entity(0, REMOTE), Err(Status::NOT_OWNED));
        assert_eq!(
            api.write_block_entity(0, REMOTE, &[]),
            Err(Status::NOT_OWNED)
        );
        assert_eq!(
            api.container_slot(0, REMOTE, 0).err(),
            Some(Status::NOT_OWNED)
        );
        assert_eq!(
            api.set_container_slot(0, REMOTE, 0, abi::Item::default()),
            Err(Status::NOT_OWNED)
        );
        assert_eq!(api.biome(0, REMOTE), Err(Status::NOT_OWNED));
        assert_eq!(
            api.heightmap(0, REMOTE.x, REMOTE.z, abi::HEIGHT_WORLD_SURFACE),
            Err(Status::NOT_OWNED)
        );
    }
}
bamboo_plugin::export_plugin!(WorldApi, static_when = test);

#[test]
fn world_cell_services_respect_island_ownership() {
    let _scene = SCENES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for threads in [0, 2] {
        let (mut h, guest, _remote) = test_scene(threads);
        h.request(&guest, PlayRequest::unsigned_command("worldapi"));
        for _ in 0..5 {
            h.tick();
        }
        let frames = guest.take_frames();
        assert!(
            super::tests::has_message(&frames, "world services verified"),
            "{threads} island threads"
        );
        h.shut_down();
    }
}

fn test_scene(threads: usize) -> (Harness, Client, Client) {
    let mut h = Harness::new_islands(2, threads);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("worldapi", std::path::Path::new("."), bamboo_plugin_v1())
            .unwrap();
    }
    h.world.install_plugins(loader.freeze().unwrap(), true);
    let guest = h.join_and_settle("Guest");
    let remote = h.join_and_settle("Remote");
    h.move_to(&remote, 408.5, 8.5);
    h.receive_all_chunks(&remote);
    let home = h.world.islands.island_of_player(guest.id).unwrap();
    let other = h.world.islands.island_of_player(remote.id).unwrap();
    assert_ne!(home, other);
    assert_eq!(
        h.world
            .islands
            .island_of_chunk(ChunkPos::new(REMOTE.x >> 4, REMOTE.z >> 4)),
        Some(other)
    );
    (h, guest, remote)
}

/// 命令把别的岛拼进来时，区块在手边也还是别人的：逐格读和成批读都读不到。
/// While a command has other islands joined, their chunks are at hand yet still foreign:
/// neither single nor bulk reads see them.
#[test]
fn chunks_joined_for_a_command_stay_foreign_to_both_kinds_of_reads() {
    let _scene = SCENES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut h, guest, remote) = test_scene(0);
    let elsewhere = crate::plugin::Ownership::of(h.player_region(&remote));
    let region = h.player_region(&guest);
    let max = abi::BlockPos {
        x: CHEST.x + 1,
        y: CHEST.y + 1,
        z: CHEST.z + 1,
    };
    let cell = abi::Area {
        dimension: 0,
        min: CHEST,
        max,
    };
    let read = |region: &mut crate::region::Region| {
        crate::plugin::scoped(region, |_, call, _| {
            let mut out = [std::mem::MaybeUninit::uninit()];
            mc_bamboo_plugin::Context::read_blocks(call, cell, &mut out).unwrap();
            let bulk = unsafe { out[0].assume_init() };
            let single = mc_bamboo_plugin::Context::read_block(call, 0, CHEST);
            ((bulk != u64::MAX).then_some(bulk), single.ok())
        })
        .unwrap()
    };
    let air = Some(u64::from(blocks::AIR));
    assert_eq!(read(region), (air, air));
    region.plugins.as_mut().unwrap().owner = Some(elsewhere);
    assert_eq!(read(region), (None, None));
    region.plugins.as_mut().unwrap().owner = None;
    h.shut_down();
}

fn item_fields() -> Vec<(String, Tag)> {
    vec![("from".into(), Tag::String("世界".into()))]
}
/// 插件看到的同一份，SDK 有自己的 `Tag`。 / The same as plugins see it; the SDK has its own `Tag`.
fn plugin_fields() -> Vec<(String, bamboo_plugin::Tag)> {
    vec![("from".into(), bamboo_plugin::Tag::String("世界".into()))]
}

fn test_item() -> ItemStack {
    let mut data = Vec::new();
    Tag::Compound(item_fields()).write_network(&mut data);
    ItemStack {
        added: vec![(kinds::CUSTOM_DATA, data)],
        ..ItemStack::new(items::DIAMOND, 3)
    }
}

#[test]
fn container_item_copy_keeps_components_and_leaves_the_slot_unchanged() {
    let _scene = SCENES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for threads in [0, 2] {
        let (mut h, guest, _remote) = test_scene(threads);
        let region = h.player_region(&guest);
        region.chunks.set_block(ITEM_CHEST, blocks::CHEST);
        crate::container::entry_at(region, ITEM_CHEST, crate::container::ContainerKind::Chest)
            .slots[0] = test_item();
        h.request(&guest, PlayRequest::unsigned_command("copycontainer"));
        h.tick();
        assert!(super::tests::has_message(
            &guest.take_frames(),
            "container item copied"
        ));
        assert_eq!(
            h.player_region(&guest).containers[&ITEM_CHEST].slots[0],
            test_item()
        );
        h.shut_down();
    }
}

#[test]
fn container_item_write_overwrites_the_stack_and_syncs_once() {
    let _scene = SCENES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for threads in [0, 2] {
        let (mut h, guest, _remote) = test_scene(threads);
        let region = h.player_region(&guest);
        region.chunks.set_block(ITEM_CHEST, blocks::CHEST);
        region.players.get_mut(&guest.id).unwrap().inventory.slots[HOTBAR_START] = test_item();
        crate::container::entry_at(region, ITEM_CHEST, crate::container::ContainerKind::Chest)
            .slots[0] = ItemStack::new(items::STICK, 1);
        h.request(
            &guest,
            PlayRequest::UseItemOn {
                hand: Hand::Main,
                pos: ITEM_CHEST,
                face: Direction::Up,
                cursor: (0.5, 1.0, 0.5),
                inside: false,
                world_border_hit: false,
                sequence: 1,
            },
        );
        h.tick();
        let menu = h.player_region(&guest).menus[&guest.id].container_id;
        guest.take_frames();
        h.request(&guest, PlayRequest::unsigned_command("writecontainer"));
        for _ in 0..3 {
            h.tick();
        }
        let frames = guest.take_frames();
        assert!(super::tests::has_message(&frames, "container item written"));
        let mut stack = Vec::new();
        test_item().write(&mut stack);
        let changes: Vec<_> = frames
            .iter()
            .filter_map(|frame| {
                if frame.id != clientbound::CONTAINER_SET_SLOT {
                    return None;
                }
                let mut packet = PacketReader::new(&frame.body);
                if packet.varint().unwrap() != menu {
                    return None;
                }
                let _ = packet.varint().unwrap();
                Some((packet.i16().unwrap(), packet.rest()))
            })
            .collect();
        assert_eq!(changes, [(0, stack.as_slice())]);
        assert_eq!(
            h.player_region(&guest).containers[&ITEM_CHEST].slots[0],
            test_item()
        );
        assert_eq!(h.player(&guest).inventory.slots[HOTBAR_START], test_item());
        h.shut_down();
    }
}
