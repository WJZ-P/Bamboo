use super::super::tests::Harness;
use super::*;
use bamboo_plugin::{Api, Plugin, Registrar, Status, abi};
use mc_bamboo_data::{blocks, items};
use mc_bamboo_nbt::{Accounter, Reader, Tag};

const CHEST: abi::BlockPos = abi::BlockPos { x: 8, y: -56, z: 8 };
const FURNACE: abi::BlockPos = abi::BlockPos { x: 9, ..CHEST };
const BREWING: abi::BlockPos = abi::BlockPos { x: 10, ..CHEST };
const REMOTE: abi::BlockPos = abi::BlockPos { x: 408, ..CHEST };

struct WorldApi(Api);

impl Plugin for WorldApi {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("worldapi", 0, 0)?;
        Ok(Self(reg.api()))
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }

    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_command(&self, player: u64, _: &str, _: u64) -> Result<(), Status> {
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
    for threads in [0, 2] {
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
