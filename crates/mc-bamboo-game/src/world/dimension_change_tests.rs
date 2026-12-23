//! 玩家和实体换维度（多维度设计稿 1.5、3.4、第 5、6 节）的测试。
//!
//! - `/execute in <维度> run tp`：玩家到下界再回来，重生包、区块中心、票挪到新维度的宿主；
//! - `/execute in` 按 `coordinate_scale` 换算坐标；
//! - 换维度的进度（`changed_dimension`、`nether_travel`）和进下界的位置；
//! - 跨维度重生：下界的重生锚（扣充能、放耗尽音效）、死在下界回主世界的出生点；
//! - 非玩家实体换维度：离开源岛、在途、进目标岛；
//! - 存档在下界的玩家进服就在下界。
//!
//! 每个测试都带改坏确认（[`TransitBreak`]）。
//!
//! Tests for players and entities changing dimension (dimension design 1.5,
//! 3.4, sections 5 and 6), each with a break-it check.

use mc_bamboo_blocks::{
    BlockState,
    entity::{Entity, mob::MobType},
    state::RESPAWN_ANCHOR_CHARGES,
};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::{blocks, packets::play::clientbound};
use mc_bamboo_protocol::packet::play::{ClientCommandKind, PlayRequest};

use super::tests::{Client, Frame, Harness, frames_with_id};
use crate::{
    dimension_change::{TRANSIT_BREAK, TransitBreak},
    inbound::PlayerId,
    island::{IslandDrive, dim_of},
    player::Player,
    region::Region,
};

/// 开着一处改坏跑 `f`，跑完关掉。
fn with_break<T>(which: Option<TransitBreak>, f: impl FnOnce() -> T) -> T {
    TRANSIT_BREAK.with(|cell| cell.set(which));
    let out = f();
    TRANSIT_BREAK.with(|cell| cell.set(None));
    out
}

/// 精确模式（齐步、内联执行器）的已加载世界，带一名收完区块、权限 4 的玩家。
fn precise_world() -> (Harness, Client) {
    let mut server = Harness::new_loaded_with_drive(2, IslandDrive::Lockstep);
    let client = server.join_and_settle("Kitten");
    player_mut(&mut server, client.id).permission_level = 4;
    (server, client)
}

/// 玩家所在的岛的 `Region`。
fn region_of(server: &mut Harness, id: PlayerId) -> &mut Region {
    let island = server
        .world
        .islands
        .island_of_player(id)
        .expect("玩家在某个岛上");
    &mut server.world.islands.get_mut(island).expect("在表里").region
}

fn player_mut(server: &mut Harness, id: PlayerId) -> &mut Player {
    region_of(server, id).players.get_mut(&id).expect("玩家在")
}

/// 玩家现在在哪个维度（按他所在的岛）。
fn dim_of_player(server: &Harness, id: PlayerId) -> DimId {
    dim_of(
        server
            .world
            .islands
            .island_of_player(id)
            .expect("玩家在某个岛上"),
    )
}

/// 维度 `dim` 里拿着区块 `chunk` 的岛的 `Region`（要已经加载）。
fn region_holding(server: &mut Harness, dim: DimId, chunk: ChunkPos) -> &mut Region {
    let island = server
        .world
        .islands
        .island_of_chunk_in(dim, chunk)
        .expect("区块加载在某个岛上");
    &mut server.world.islands.get_mut(island).expect("在表里").region
}

/// 推进到维度 `dim` 的区块 `chunk` 加载出来。
fn load_in(server: &mut Harness, dim: DimId, chunk: ChunkPos) {
    server.world.force_chunk_in(dim, chunk, true);
    for _ in 0..64 {
        if server
            .world
            .islands
            .island_of_chunk_in(dim, chunk)
            .is_some()
        {
            return;
        }
        server.tick();
    }
    panic!("{dim} 的区块 {chunk:?} 没能加载");
}

/// 读一个 VarInt。
fn read_varint(bytes: &[u8], at: &mut usize) -> i32 {
    let mut value = 0i32;
    for shift in 0..5 {
        let byte = bytes[*at];
        *at += 1;
        value |= i32::from(byte & 0x7f) << (7 * shift);
        if byte & 0x80 == 0 {
            break;
        }
    }
    value
}

/// 重生包里的维度键和 `dataToKeep`（最后一个字节）。
fn respawn_of(frame: &Frame) -> (String, u8) {
    let body = &frame.body;
    let mut at = 0;
    let _dimension_type = read_varint(body, &mut at);
    let len = read_varint(body, &mut at) as usize;
    let key = String::from_utf8(body[at..at + len].to_vec()).expect("UTF-8");
    (key, *body.last().expect("非空"))
}

/// 发一条命令、推进一刻，返回这一刻收到的帧。
fn run(server: &mut Harness, client: &Client, command: &str) -> Vec<Frame> {
    client.take_frames();
    server.request(client, PlayRequest::unsigned_command(command.to_owned()));
    server.tick();
    client.take_frames()
}

/// 像客户端那样确认最近一次传送（排进队列，下一刻处理）：跨维度之后要靠它结束
/// `isChangingDimension`。
///
/// Confirms the latest teleport as a client does (queued for the next tick): after a
/// cross-dimension trip it ends `isChangingDimension`.
pub(super) fn confirm_latest_teleport(server: &mut Harness, client: &Client) {
    let player = player_mut(server, client.id);
    let id = player.teleport.latest_id;
    let at = player.teleport.awaiting_position.expect("有传送等着确认");
    let (yaw, pitch) = (player.yaw, player.pitch);
    server.request(
        client,
        PlayRequest::AcceptTeleportation {
            id,
            x: at.x,
            y: at.y,
            z: at.z,
            yaw,
            pitch,
        },
    );
}

/// 帧 `id` 第一次出现的下标。
fn index_of(frames: &[Frame], id: i32) -> Option<usize> {
    frames.iter().position(|frame| frame.id == id)
}

/// 玩家用 `/execute in minecraft:the_nether run tp` 进下界再回主世界：发维度键对的重生包
/// （`dataToKeep = 3`），重生包之后先是位置再是新的区块中心，不发旧维度的 forget；人在对应
/// 维度的岛上，玩家票只挂在新维度的宿主上。改坏确认：留着旧视野时重生包之后有 forget；
/// 不撤旧票时主世界的宿主还有这名玩家的票。
///
/// `/execute in minecraft:the_nether run tp` into the nether and back: a
/// respawn packet with the right key and `dataToKeep = 3`, then the position
/// and the new chunk centre, no forgets for the old dimension; the player is
/// on an island of that dimension and the player ticket only on the new
/// dimension's host. Break-it: keeping the old view sends forgets after the
/// respawn; keeping the old ticket leaves one on the overworld host.
#[test]
fn a_player_goes_to_the_nether_and_back() {
    fn trip(which: Option<TransitBreak>) -> (bool, bool) {
        with_break(which, || {
            let (mut server, client) = precise_world();
            let frames = run(
                &mut server,
                &client,
                "execute in minecraft:the_nether run tp @s 100.5 70 100.5",
            );
            assert_eq!(dim_of_player(&server, client.id), DimId::Nether);
            let respawns = frames_with_id(&frames, clientbound::RESPAWN);
            assert_eq!(respawns.len(), 1, "一个重生包");
            assert_eq!(
                respawn_of(respawns[0]),
                ("minecraft:the_nether".to_owned(), 3)
            );
            let respawn = index_of(&frames, clientbound::RESPAWN).expect("有");
            let position = index_of(&frames, clientbound::PLAYER_POSITION).expect("有位置包");
            let center =
                index_of(&frames, clientbound::SET_CHUNK_CACHE_CENTER).expect("有区块中心");
            assert!(
                respawn < position && position < center,
                "重生 → 位置 → 中心"
            );
            let player = player_mut(&mut server, client.id);
            assert_eq!(player.position(), Vec3::new(100.5, 70.0, 100.5));
            assert_eq!(player.dim, DimId::Nether);
            let no_forgets = frames_with_id(&frames, clientbound::FORGET_LEVEL_CHUNK).is_empty();
            let centers = server.world.master.ticket_centers.get(&client.id).copied();
            assert_eq!(centers, Some((DimId::Nether, ChunkPos::new(6, 6))));
            let overworld_clear = server
                .world
                .master
                .host
                .director()
                .tickets()
                .player_centers()
                .is_empty();
            // 回主世界。 / Back to the overworld.
            let frames = run(
                &mut server,
                &client,
                "execute in minecraft:overworld run tp @s 0.5 -60 0.5",
            );
            assert_eq!(dim_of_player(&server, client.id), DimId::Overworld);
            let respawns = frames_with_id(&frames, clientbound::RESPAWN);
            assert_eq!(
                respawn_of(respawns[0]),
                ("minecraft:overworld".to_owned(), 3)
            );
            (no_forgets, overworld_clear)
        })
    }
    assert_eq!(trip(None), (true, true));
    assert!(
        !trip(Some(TransitBreak::KeepOldView)).0,
        "留着旧视野没有被抓到"
    );
    assert!(
        !trip(Some(TransitBreak::KeepOldTicket)).1,
        "不撤旧票没有被抓到"
    );
}

/// `/execute in` 照 `CommandSourceStack.withLevel` 换算坐标：主世界 x = 80 的 `~` 到下界是 10。
/// 改坏确认：不缩放时落在 80。
///
/// `/execute in` scales like `CommandSourceStack.withLevel`: `~` at
/// overworld x = 80 is 10 in the nether. Break-it: unscaled it lands at 80.
#[test]
fn execute_in_scales_relative_coordinates() {
    fn land(which: Option<TransitBreak>) -> Vec3 {
        with_break(which, || {
            let (mut server, client) = precise_world();
            run(&mut server, &client, "tp @s 80.5 -60 16.5");
            run(
                &mut server,
                &client,
                "execute in minecraft:the_nether run tp @s ~ 70 ~",
            );
            assert_eq!(dim_of_player(&server, client.id), DimId::Nether);
            player_mut(&mut server, client.id).position()
        })
    }
    assert_eq!(land(None), Vec3::new(10.0625, 70.0, 2.0625));
    assert_eq!(
        land(Some(TransitBreak::NoScale)),
        Vec3::new(80.5, 70.0, 16.5),
        "不缩放没有被抓到"
    );
}

/// 换维度的进度：主世界 → 下界记下进下界的位置、触发 `changed_dimension`；下界 → 主世界
/// 触发 `nether_travel`（起点是进下界的位置）并清掉它。改坏确认：不触发时什么都没有。
///
/// The dimension change advancements: overworld → nether records the
/// entered position and fires `changed_dimension`; nether → overworld fires
/// `nether_travel` from that position and clears it. Break-it: without
/// triggers nothing is recorded.
#[test]
fn changing_dimension_fires_the_advancement_triggers() {
    fn trip(which: Option<TransitBreak>) -> (Option<Vec3>, Vec<&'static str>) {
        with_break(which, || {
            let (mut server, client) = precise_world();
            run(
                &mut server,
                &client,
                "execute in minecraft:the_nether run tp @s 8.5 70 8.5",
            );
            let entered = player_mut(&mut server, client.id).entered_nether_position;
            let mut fired: Vec<&'static str> = region_of(&mut server, client.id)
                .pending_triggers
                .iter()
                .map(|event| event.trigger)
                .collect();
            run(
                &mut server,
                &client,
                "execute in minecraft:overworld run tp @s 0.5 -60 0.5",
            );
            fired.extend(
                region_of(&mut server, client.id)
                    .pending_triggers
                    .iter()
                    .map(|event| event.trigger),
            );
            assert_eq!(
                player_mut(&mut server, client.id).entered_nether_position,
                None,
                "回到主世界清掉"
            );
            (entered, fired)
        })
    }
    let (entered, fired) = trip(None);
    assert!(entered.is_some(), "进下界记下位置");
    assert_eq!(
        fired,
        [
            "minecraft:changed_dimension",
            "minecraft:changed_dimension",
            "minecraft:nether_travel"
        ]
    );
    let (entered, fired) = trip(Some(TransitBreak::NoTriggers));
    assert!(entered.is_none() && fired.is_empty(), "不触发没有被抓到");
}

/// 主世界里死了、重生点是下界有电的重生锚：在锚边上重生，锚扣一格电，玩家收到耗尽音效。
/// 改坏确认：当成同维度在原地找时找不到锚，回到世界出生点（主世界）。
///
/// Dying in the overworld with a charged nether anchor as the respawn point:
/// respawn beside the anchor, the anchor loses a charge and the player hears
/// the deplete sound. Break-it: looked up locally the anchor is not found and
/// the player respawns at the world spawn (overworld).
#[test]
fn respawning_at_a_nether_anchor_crosses_dimensions() {
    fn respawn(which: Option<TransitBreak>) -> (DimId, i32, bool) {
        with_break(which, || {
            let (mut server, client) = precise_world();
            let anchor = BlockPos::new(8, 64, 8);
            let chunk = anchor.chunk();
            load_in(&mut server, DimId::Nether, chunk);
            {
                let region = region_holding(&mut server, DimId::Nether, chunk);
                let charged = BlockState(blocks::RESPAWN_ANCHOR).with(RESPAWN_ANCHOR_CHARGES, 2);
                region
                    .chunks
                    .set_block(anchor.offset(0, -1, 0), blocks::OBSIDIAN);
                region.chunks.set_block(anchor, charged.0);
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    region
                        .chunks
                        .set_block(anchor.offset(dx, -1, dz), blocks::OBSIDIAN);
                }
            }
            {
                let player = player_mut(&mut server, client.id);
                player.respawn = Some(crate::world_state::RespawnData::of(
                    DimId::Nether,
                    anchor,
                    0.0,
                    0.0,
                ));
                player.respawn_forced = false;
            }
            run(&mut server, &client, "kill @s");
            client.take_frames();
            server.request(
                &client,
                PlayRequest::ClientCommand {
                    action: ClientCommandKind::PerformRespawn,
                },
            );
            server.tick();
            let frames = client.take_frames();
            let dim = dim_of_player(&server, client.id);
            let charges = BlockState(
                region_holding(&mut server, DimId::Nether, chunk)
                    .chunks
                    .block(anchor)
                    .expect("加载着"),
            )
            .get(RESPAWN_ANCHOR_CHARGES);
            let sound = !frames_with_id(&frames, clientbound::SOUND).is_empty();
            (dim, charges, sound)
        })
    }
    assert_eq!(respawn(None), (DimId::Nether, 1, true));
    assert_eq!(
        respawn(Some(TransitBreak::LocalRespawn)).0,
        DimId::Overworld,
        "在原地找没有被抓到"
    );
}

/// 死在下界、没有自己的重生点：回主世界的世界出生点重生，收到主世界的重生包（`dataToKeep = 0`）。
/// 改坏确认：在原地（下界）找世界出生点时人还在下界。
///
/// Dying in the nether without a respawn point: respawn at the world spawn
/// in the overworld with an overworld respawn packet (`dataToKeep = 0`).
/// Break-it: searching locally keeps the player in the nether.
#[test]
fn dying_in_the_nether_respawns_in_the_overworld() {
    fn respawn(which: Option<TransitBreak>) -> DimId {
        with_break(which, || {
            let (mut server, client) = precise_world();
            run(
                &mut server,
                &client,
                "execute in minecraft:the_nether run tp @s 8.5 70 8.5",
            );
            // 换维度后客户端确认新维度的传送（结束 `isChangingDimension`），之后 `/kill`
            // 才打得到。
            // After the dimension change the client confirms the teleport in the new
            // dimension (ending `isChangingDimension`); only then does `/kill` land.
            confirm_latest_teleport(&mut server, &client);
            server.load_player(&client);
            server.tick();
            run(&mut server, &client, "kill @s");
            client.take_frames();
            server.request(
                &client,
                PlayRequest::ClientCommand {
                    action: ClientCommandKind::PerformRespawn,
                },
            );
            server.tick();
            let frames = client.take_frames();
            let dim = dim_of_player(&server, client.id);
            if dim == DimId::Overworld {
                let respawns = frames_with_id(&frames, clientbound::RESPAWN);
                assert_eq!(
                    respawn_of(respawns[0]),
                    ("minecraft:overworld".to_owned(), 0)
                );
                assert!(!player_mut(&mut server, client.id).dead);
            }
            dim
        })
    }
    assert_eq!(respawn(None), DimId::Overworld);
    assert_eq!(
        respawn(Some(TransitBreak::LocalRespawn)),
        DimId::Nether,
        "在原地找没有被抓到"
    );
}

/// 非玩家实体换维度：`/execute in minecraft:the_nether run tp @e[type=pig]` 把猪从主世界的岛上
/// 取出来，目的地加载出来以后放进下界的岛，网络编号不变，位置是目标点。改坏确认：到达时不改
/// 位置就还在原来的坐标。
///
/// A non-player entity changing dimension: the pig leaves the overworld
/// island and, once the destination is loaded, enters a nether island with
/// the same network id at the target. Break-it: without placing it keeps its
/// old coordinates.
#[test]
fn an_entity_goes_to_the_nether() {
    fn send(which: Option<TransitBreak>) -> (f64, f64) {
        with_break(which, || {
            let (mut server, client) = precise_world();
            let uid = {
                let region = region_of(&mut server, client.id);
                let (mut level, ticks) = region.block_level();
                let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
                world.spawn_entity(Entity::by_mob_type(
                    MobType::Pig,
                    Vec3::new(2.5, -60.0, 2.5),
                ))
            };
            let values = vec![("example:trip".into(), mc_bamboo_nbt::Tag::Long(29))];
            region_of(&mut server, client.id)
                .entities
                .persistent_data_mut()
                .insert(uid, values.clone());
            run(
                &mut server,
                &client,
                "execute in minecraft:the_nether run tp @e[type=minecraft:pig] 24.5 70 24.5",
            );
            assert!(
                region_of(&mut server, client.id)
                    .entities
                    .public_at(uid)
                    .is_none(),
                "猪离开了主世界"
            );
            assert!(
                !region_of(&mut server, client.id)
                    .entities
                    .persistent_data()
                    .contains_key(&uid)
            );
            for _ in 0..8 {
                server.tick();
            }
            let chunk = ChunkPos::new(1, 1);
            let region = region_holding(&mut server, DimId::Nether, chunk);
            assert_eq!(region.entities.persistent_data().get(&uid), Some(&values));
            let position = region
                .entities
                .public_at(uid)
                .expect("猪到了下界，编号不变")
                .position;
            (position.x, position.z)
        })
    }
    assert_eq!(send(None), (24.5, 24.5));
    assert_eq!(
        send(Some(TransitBreak::EntityKeepsPosition)),
        (2.5, 2.5),
        "到达不改位置没有被抓到"
    );
}

/// 存档里 `Dimension` 是下界的玩家进服就在下界：登录包的维度是下界，人在下界的岛上，存档的
/// `Dimension` 写回下界。改坏确认：一律进主世界时人在主世界。
///
/// A player saved in the nether joins there: the login packet names the
/// nether, the player is on a nether island and the save writes the nether
/// back. Break-it: joining the overworld regardless lands in the overworld.
#[test]
fn a_player_saved_in_the_nether_joins_the_nether() {
    fn join(which: Option<TransitBreak>) -> DimId {
        with_break(which, || {
            let mut server = Harness::new_loaded_with_drive(2, IslandDrive::Lockstep);
            let uuid = uuid::Uuid::from_u128(0x1234);
            let mut data = mc_bamboo_storage::player_data::PlayerData {
                dimension: "minecraft:the_nether".to_owned(),
                position: [8.5, 70.0, 8.5],
                ..Default::default()
            };
            data.uuid = [0, 0, 0, 0x1234];
            let bytes = data.to_gzip().expect("能编码");
            let client = server.join_uuid_with_data("Kitten", uuid, Some(bytes));
            for _ in 0..4 {
                server.tick();
            }
            let dim = dim_of_player(&server, client.id);
            let saved = crate::player_save::runtime_player_data(player_mut(&mut server, client.id));
            assert_eq!(saved.dimension, dim.key());
            dim
        })
    }
    assert_eq!(join(None), DimId::Nether);
    assert_eq!(
        join(Some(TransitBreak::JoinOverworld)),
        DimId::Overworld,
        "一律进主世界没有被抓到"
    );
}

/// 下界的玩家扔出的末影珍珠：珍珠票挂在下界的宿主上，主世界的宿主没有。改坏确认：一律挂到
/// 主世界时主世界的宿主有珍珠票、下界的没有。
///
/// An ender pearl thrown by a player in the nether is ticketed on the nether
/// host, not the overworld's. Break-it: ticketing everything on the overworld
/// puts it there instead.
#[test]
fn a_pearl_in_the_nether_is_ticketed_in_the_nether() {
    fn pearl_tickets(server: &Harness, dim: DimId) -> usize {
        let Some(host) = server.world.master.host.get(dim) else {
            return 0;
        };
        let tickets = host.director().tickets();
        tickets
            .ticket_positions()
            .into_iter()
            .map(|pos| {
                tickets
                    .tickets_at(pos)
                    .iter()
                    .filter(|ticket| ticket.ty == mc_bamboo_world::ticket::TicketType::EnderPearl)
                    .count()
            })
            .sum()
    }
    fn throw(which: Option<TransitBreak>) -> (usize, usize) {
        with_break(which, || {
            let (mut server, client) = precise_world();
            run(
                &mut server,
                &client,
                "execute in minecraft:the_nether run tp @s 8.5 100 8.5",
            );
            assert_eq!(dim_of_player(&server, client.id), DimId::Nether);
            let region = region_of(&mut server, client.id);
            let player = region.players.get_mut(&client.id).expect("玩家在");
            let main = player.inventory.hand_slot(mc_bamboo_core::Hand::Main);
            player.inventory.slots[main] =
                mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::ENDER_PEARL, 1);
            assert!(crate::player_egg::throw(
                region,
                client.id,
                mc_bamboo_core::Hand::Main
            ));
            server.tick();
            (
                pearl_tickets(&server, DimId::Nether),
                pearl_tickets(&server, DimId::Overworld),
            )
        })
    }
    assert_eq!(throw(None), (1, 0));
    assert_eq!(
        throw(Some(TransitBreak::OverworldPearlTickets)),
        (0, 1),
        "珍珠票挂错维度没有被抓到"
    );
}

/// 缺省配置（多岛、混合驱动、计算池、存档）下玩家进下界再回来：人到了下界的岛上、收到下界
/// 落点的区块，回来以后在主世界、连接没断。
///
/// With the default setup (islands, hybrid drive, compute pool, saving) a
/// player goes to the nether and back: lands on a nether island, receives
/// the chunk under the landing, returns to the overworld, and stays connected.
#[test]
fn a_round_trip_works_with_the_default_setup() {
    let root = std::env::temp_dir().join(format!(
        "bamboo-dimension-round-trip-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let mut server = Harness::new_islands_hybrid_with_save(2, &root, 2, 2, false);
    let client = server.join_and_settle("Kitten");
    player_mut(&mut server, client.id).permission_level = 4;
    client.take_frames();
    server.request(
        &client,
        PlayRequest::unsigned_command(
            "execute in minecraft:the_nether run tp @s 8.5 100 8.5".to_owned(),
        ),
    );
    let mut nether_chunk = false;
    for _ in 0..200 {
        server.tick();
        server.acknowledge_batch(&client, 64.0);
        let frames = client.take_frames();
        nether_chunk |= super::tests::received_chunks(&frames).contains(&ChunkPos::new(0, 0))
            && server.world.islands.island_of_player(client.id).map(dim_of) == Some(DimId::Nether);
        if nether_chunk {
            break;
        }
    }
    assert!(!client.is_closed(), "连接没断");
    assert_eq!(dim_of_player(&server, client.id), DimId::Nether);
    assert!(nether_chunk, "收到下界落点的区块");
    server.request(
        &client,
        PlayRequest::unsigned_command(
            "execute in minecraft:overworld run tp @s 0.5 -60 0.5".to_owned(),
        ),
    );
    for _ in 0..20 {
        server.tick();
    }
    assert!(!client.is_closed(), "连接没断");
    assert_eq!(dim_of_player(&server, client.id), DimId::Overworld);
    server.shut_down();
    let _ = std::fs::remove_dir_all(&root);
}

/// 在主世界岛上立一座沿 X 的门：内框 x 0..=1、y -60..=-58、z = 0，黑曜石框。
///
/// Build an X-axis portal on the overworld island: inside x 0..=1,
/// y -60..=-58, z = 0, framed with obsidian.
fn build_overworld_portal(server: &mut Harness, id: PlayerId) {
    let region = region_of(server, id);
    let (mut level, ticks) = region.block_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    let portal = BlockState(blocks::NETHER_PORTAL).with(
        mc_bamboo_blocks::state::HORIZONTAL_AXIS,
        mc_bamboo_core::Axis::X,
    );
    for x in -1..=2 {
        for y in -61..=-57 {
            let pos = BlockPos::new(x, y, 0);
            let frame = x == -1 || x == 2 || y == -61 || y == -57;
            let state = if frame {
                BlockState(blocks::OBSIDIAN)
            } else {
                portal
            };
            world.set_block(pos, state, 18);
        }
    }
}

fn portal_blocks_near(region: &Region, center: BlockPos, radius: i32) -> Vec<BlockPos> {
    let mut found = Vec::new();
    for x in center.x - radius..=center.x + radius {
        for z in center.z - radius..=center.z + radius {
            for y in 0..128 {
                let pos = BlockPos::new(x, y, z);
                if region.chunks.block(pos) == Some(blocks::NETHER_PORTAL)
                    || region
                        .chunks
                        .block(pos)
                        .is_some_and(|state| BlockState(state).is(blocks::NETHER_PORTAL))
                {
                    found.push(pos);
                }
            }
        }
    }
    found
}

/// 玩家站进点着的门：等够游戏规则的刻数到下界，出口有门；走出去再走回来，回到原来那座门。
///
/// A player in a lit portal reaches the nether after the rule's delay with a
/// portal at the exit; stepping out and back in returns to the original
/// portal.
#[test]
fn a_player_walks_through_a_nether_portal_and_back() {
    // 玩家继承 `LivingEntity`，横穿轴（z）由 `resetForwardDirectionOfRelativePortalPosition` 归中到 0.5，
    // 沿门轴（x = 0.5）保留偏心相对位置。
    // `Player` inherits `LivingEntity.resetForwardDirectionOfRelativePortalPosition`,
    // centering `z` at 0.5 while preserving the off-centre `x = 0.5` along the portal.
    assert_eq!(
        walk_through_and_back(None),
        (true, Vec3::new(0.5, -60.0, 0.5))
    );
    assert_ne!(
        walk_through_and_back(Some(TransitBreak::PortalSkipsSearch)).1,
        Vec3::new(0.5, -60.0, 0.5),
        "不找现成的门没有被抓到"
    );
    assert_ne!(
        walk_through_and_back(Some(TransitBreak::PortalIgnoresRelative)).1,
        Vec3::new(0.5, -60.0, 0.5),
        "不用相对位置没有被抓到"
    );
}

/// 走一趟，返回（下界出口有门、回到主世界的位置）。
fn walk_through_and_back(which: Option<TransitBreak>) -> (bool, Vec3) {
    with_break(which, walk_through_and_back_inner)
}

fn walk_through_and_back_inner() -> (bool, Vec3) {
    let (mut server, client) = precise_world();
    run(
        &mut server,
        &client,
        "gamerule players_nether_portal_default_delay 3",
    );
    build_overworld_portal(&mut server, client.id);
    // 偏离门中线进门，出口的相对位置才看得出来。
    // Enter off the middle so the relative exit shows.
    server.move_to_position(&client, Vec3::new(0.5, -60.0, 0.25));
    let mut arrived = false;
    for _ in 0..120 {
        server.tick();
        if dim_of_player(&server, client.id) == DimId::Nether {
            arrived = true;
            break;
        }
    }
    assert!(arrived, "玩家到了下界");
    // 客户端确认新维度的传送，`isChangingDimension` 结束、传送门冷却才开始走。
    // The client confirms the teleport in the new dimension: `isChangingDimension` ends and
    // the portal cooldown starts counting.
    confirm_latest_teleport(&mut server, &client);
    server.tick();
    let position = player_mut(&mut server, client.id).position();
    let exit = BlockPos::containing(position);
    let region = region_of(&mut server, client.id);
    let exit_has_portal = !portal_blocks_near(region, exit, 2).is_empty();
    // 走出门外等冷却过去，再走回门里。 / Step out, let the cooldown pass, step back in.
    // 远过 10 格才直接放过去（近的移动包要等客户端确认传送）。
    // Over 10 blocks to be placed directly (short moves wait for the
    // client's teleport ack).
    server.move_to_position(&client, position.add(Vec3::new(0.0, 0.0, 12.0)));
    for _ in 0..20 {
        server.tick();
    }
    server.move_to_position(&client, position);
    let mut back = false;
    for _ in 0..120 {
        server.tick();
        if dim_of_player(&server, client.id) == DimId::Overworld {
            back = true;
            break;
        }
    }
    assert!(back, "玩家回到了主世界");
    (
        exit_has_portal,
        player_mut(&mut server, client.id).position(),
    )
}

#[test]
fn mode_history_survives_dimension_change_respawn_and_save() {
    fn check_respawn(frames: &[Frame]) {
        let packets = frames_with_id(frames, clientbound::RESPAWN);
        assert_eq!(packets.len(), 1);
        let mut r = mc_bamboo_protocol::codec::Reader::new(&packets[0].body);
        r.varint().unwrap();
        r.string(32767).unwrap();
        r.i64().unwrap();
        assert_eq!(r.varint(), Ok(0));
        assert_eq!(r.varint(), Ok(3)); // Adventure + 1
    }
    let (mut server, client) = precise_world();
    run(&mut server, &client, "gamemode adventure");
    run(&mut server, &client, "gamemode survival");
    run(&mut server, &client, "gamemode survival");
    let frames = run(
        &mut server,
        &client,
        "execute in minecraft:the_nether run tp @s 2 70 2",
    );
    check_respawn(&frames);
    confirm_latest_teleport(&mut server, &client);
    server.load_player(&client);
    server.tick();
    run(&mut server, &client, "kill @s");
    server.request(
        &client,
        PlayRequest::ClientCommand {
            action: ClientCommandKind::PerformRespawn,
        },
    );
    server.tick();
    check_respawn(&client.take_frames());
    let saved = crate::player_save::runtime_player_data(player_mut(&mut server, client.id));
    let bytes = saved.to_gzip().unwrap();
    let decoded = mc_bamboo_storage::player_data::PlayerData::from_gzip(&bytes).unwrap();
    assert_eq!(decoded.previous_game_type, Some(2));

    let other = server.join_uuid_with_data("Explorer", uuid::Uuid::from_u128(77), Some(bytes));
    server.tick();
    player_mut(&mut server, other.id).permission_level = 4;
    check_respawn(&run(
        &mut server,
        &other,
        "execute in minecraft:the_nether run tp @s 2 70 2",
    ));
}

/// 重生包里的传送门冷却（`CommonPlayerSpawnInfo.portalCooldown`）。
fn respawn_portal_cooldown(frame: &Frame) -> i32 {
    let body = &frame.body;
    let mut at = 0;
    let _dimension_type = read_varint(body, &mut at);
    let len = read_varint(body, &mut at) as usize;
    // 维度键、种子、游戏模式。 / Dimension key, seed, game mode.
    at += len + 8 + 1;
    let _previous_game_mode = read_varint(body, &mut at);
    // `isDebug`、`isFlat`。
    at += 2;
    let has_death = body[at] != 0;
    at += 1;
    if has_death {
        let len = read_varint(body, &mut at) as usize;
        at += len + 8;
    }
    read_varint(body, &mut at)
}

#[test]
fn cross_dimension_command_preserves_the_last_portal_cooldown_tick() {
    let (mut server, client) = precise_world();
    player_mut(&mut server, client.id).portal.cooldown = 1;
    let frames = run(
        &mut server,
        &client,
        "execute in minecraft:the_nether run tp @s 2 70 2",
    );
    let respawn = frames_with_id(&frames, clientbound::RESPAWN);
    assert_eq!(respawn.len(), 1);
    assert_eq!(respawn_portal_cooldown(respawn[0]), 1);
    assert_eq!(player_mut(&mut server, client.id).portal.cooldown, 1);
}

/// 走进下界传送门：重生包带 `handlePortal` 刚设上的冷却 10（`createCommonSpawnInfo` 用
/// `getPortalCooldown()`），和服务端到达时的冷却一样。改坏确认：固定发 0 时这里是 0。
///
/// Walking through a nether portal: the respawn packet carries the 10 that
/// `handlePortal` has just set (`createCommonSpawnInfo` uses
/// `getPortalCooldown()`), the server's value on arrival. Break-it: sending a
/// fixed 0 shows 0 here.
#[test]
fn a_portal_trip_sends_the_real_portal_cooldown() {
    let (mut server, client) = precise_world();
    run(
        &mut server,
        &client,
        "gamerule players_nether_portal_default_delay 3",
    );
    build_overworld_portal(&mut server, client.id);
    server.move_to_position(&client, Vec3::new(0.5, -60.0, 0.5));
    client.take_frames();
    let mut frames = Vec::new();
    for _ in 0..120 {
        server.tick();
        frames.extend(client.take_frames());
        if dim_of_player(&server, client.id) == DimId::Nether {
            break;
        }
    }
    assert_eq!(dim_of_player(&server, client.id), DimId::Nether);
    let respawns = frames_with_id(&frames, clientbound::RESPAWN);
    assert_eq!(respawns.len(), 1, "一个重生包");
    let sent = respawn_portal_cooldown(respawns[0]);
    assert_eq!(sent, 10);
    assert_eq!(sent, player_mut(&mut server, client.id).portal.cooldown);
}

/// `ServerPlayer.teleportTo`（`/tp`，同维度和跨维度）成功以后 `resetFlyingTicks`：悬空计数归零。
/// 同维度的命令在刻首执行，这一刻的 `tick` 再加一，是 1；跨维度在刻尾到达，是 0。跨维度到达
/// 本身（`teleport` 那一支）不清，单测在 `player_move`。改坏确认：去掉同维度、跨维度那一处，
/// 那一步各是 71。
///
/// `ServerPlayer.teleportTo` (`/tp`, same and cross dimension) calls
/// `resetFlyingTicks` once it succeeds. A same-dimension command runs at the tick
/// head and this tick's `tick` adds one, giving 1; a cross-dimension trip lands
/// at the tick tail, giving 0. The cross-dimension arrival itself (`teleport`)
/// keeps the count, unit-tested in `player_move`. Break-it: dropping either
/// reset leaves 71 at that step.
#[test]
fn teleport_commands_reset_the_flying_ticks() {
    // 客户端说自己悬空了 70 刻（不悬空时每刻 `tick` 都会清零）。
    // The client has reported floating for 70 ticks (without it every `tick` clears the count).
    fn float(server: &mut Harness, id: PlayerId) {
        let motion = &mut player_mut(server, id).motion;
        motion.client_is_floating = true;
        motion.above_ground_ticks = 70;
    }
    let (mut server, client) = precise_world();
    float(&mut server, client.id);
    run(&mut server, &client, "tp @s 5.5 -60 5.5");
    assert_eq!(
        player_mut(&mut server, client.id).motion.above_ground_ticks,
        1,
        "同维度 /tp"
    );
    float(&mut server, client.id);
    run(
        &mut server,
        &client,
        "execute in minecraft:the_nether run tp @s 100.5 70 100.5",
    );
    assert_eq!(dim_of_player(&server, client.id), DimId::Nether);
    assert_eq!(
        player_mut(&mut server, client.id).motion.above_ground_ticks,
        0,
        "跨维度 /tp"
    );
}

/// 物品和猪站进门里：下一刻（非玩家等待 0）就离开主世界，在下界的出口门边出现，冷却 300。
///
/// An item and a pig in the portal leave the overworld at once (no wait for
/// non-players) and appear by the nether exit portal with a 300-tick
/// cooldown.
#[test]
fn an_item_and_a_pig_go_through_a_nether_portal() {
    let (mut server, client) = precise_world();
    build_overworld_portal(&mut server, client.id);
    let (item, pig) = {
        let region = region_of(&mut server, client.id);
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let item = world.spawn_entity(Entity::ground_item(
            Vec3::new(0.5, -59.0, 0.5),
            mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::STONE, 1),
        ));
        let pig = world.spawn_entity(Entity::by_mob_type(
            MobType::Pig,
            Vec3::new(1.0, -60.0, 0.5),
        ));
        (item, pig)
    };
    let mut landed = [None, None];
    for _ in 0..60 {
        server.tick();
        for (slot, uid) in [item, pig].into_iter().enumerate() {
            for island in server.world.islands.iter() {
                if dim_of(island.id) == DimId::Nether
                    && let Some(public) = island.region.entities.public_at(uid)
                {
                    landed[slot] = Some(BlockPos::containing(public.position));
                }
            }
        }
        if landed.iter().all(Option::is_some) {
            break;
        }
    }
    for (name, at) in ["物品", "猪"].into_iter().zip(landed) {
        let at = at.unwrap_or_else(|| panic!("{name}到了下界"));
        let region = region_holding(&mut server, DimId::Nether, at.chunk());
        assert!(
            !portal_blocks_near(region, at, 3).is_empty(),
            "{name}的出口有门：{at:?}"
        );
    }
}

/// 主世界的门在随机刻里刷僵尸猪灵：站在门底的黑曜石上，冷却 300。
///
/// An overworld portal spawns zombified piglins on random ticks: standing on
/// the obsidian under the portal with a 300-tick cooldown.
#[test]
fn an_overworld_portal_spawns_zombified_piglins() {
    let (mut server, client) = precise_world();
    run(&mut server, &client, "difficulty hard");
    // 测试世界缺省关了刷怪。 / The test world disables mob spawning.
    run(&mut server, &client, "gamerule spawn_mobs true");
    build_overworld_portal(&mut server, client.id);
    let region = region_of(&mut server, client.id);
    let (mut level, ticks) = region.block_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    let portal = BlockPos::new(1, -58, 0);
    let mut spawned = None;
    for _ in 0..20_000 {
        let state = world.block_state(portal);
        state.random_tick(&mut world, portal);
        let found = world.live_entities().into_iter().find_map(|entity| {
            entity
                .kind
                .mob()
                .filter(|mob| mob.mob_type == MobType::ZombifiedPiglin)
                .map(|mob| (entity.position, mob.portal_cooldown))
        });
        if found.is_some() {
            spawned = found;
            break;
        }
    }
    let (position, cooldown) = spawned.expect("刷出了僵尸猪灵");
    assert_eq!(position.y, -60.0);
    assert_eq!((position.x, position.z), (1.5, 0.5));
    assert_eq!(cooldown, 300);
}

/// 传送门索引：方圆以内最近的门在没加载的区块里（卸载时记下的），解析时先把那个区块拉起来。
/// 改坏确认：只查已加载区块时那个区块不会被加载。
///
/// The portal index: when the closest portal lies in an unloaded chunk
/// (recorded at unload), resolving loads that chunk first. Break-it: with
/// loaded chunks only, the chunk is never loaded.
#[test]
fn an_indexed_portal_in_an_unloaded_chunk_is_loaded_first() {
    fn resolve(which: Option<TransitBreak>) -> bool {
        with_break(which, || {
            let (mut server, _client) = precise_world();
            let far = ChunkPos::new(17, 0);
            let mut store = mc_bamboo_world::poi::PoiStore::new();
            store.install_chunk(far, None);
            store.add(
                BlockPos::new(280, -60, 0),
                crate::portal_index::portal_kind().expect("有这个类型"),
            );
            let column = store.take_column(far);
            server
                .world
                .master
                .host
                .get_mut(DimId::Overworld)
                .expect("主世界宿主")
                .record_unloaded_poi_for_test(far, &column);
            let trip = super::portal_landing::PortalTrip {
                from: DimId::Nether,
                to: DimId::Overworld,
                target: BlockPos::new(190, -60, 0),
                entry_axis: mc_bamboo_core::Axis::X,
                relative: Vec3::new(0.5, 0.0, 0.0),
                dimensions: (0.6, 1.8),
                spectator: false,
            };
            let mut loaded_far = false;
            for _ in 0..200 {
                let exit = server.world.resolve_nether_portal(trip);
                loaded_far |= server
                    .world
                    .islands
                    .island_of_chunk_in(DimId::Overworld, far)
                    .is_some();
                if !matches!(exit, super::portal_landing::PortalExit::Wait) {
                    break;
                }
                server.tick();
            }
            loaded_far
        })
    }
    assert!(resolve(None), "索引里的门所在的区块被拉起来了");
    assert!(
        !resolve(Some(TransitBreak::PortalLoadedOnly)),
        "只查已加载区块没有被抓到"
    );
}

/// 矿车、船和箭也过门（`VehicleEntity` 冷却 10，`Projectile` 冷却 2）。
///
/// Minecarts, boats and arrows go through as well (`VehicleEntity` cooldown
/// 10, `Projectile` 2).
#[test]
fn vehicles_and_projectiles_go_through_a_nether_portal() {
    let (mut server, client) = precise_world();
    build_overworld_portal(&mut server, client.id);
    let uids = {
        let region = region_of(&mut server, client.id);
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        [
            world.spawn_entity(Entity::minecart(
                mc_bamboo_blocks::entity::minecart::MinecartKind::Rideable,
                Vec3::new(0.5, -60.0, 0.5),
            )),
            world.spawn_entity(Entity::boat(
                mc_bamboo_data::registries::entity_type::OAK_BOAT,
                Vec3::new(1.5, -60.0, 0.5),
            )),
            world.spawn_entity(Entity::arrow(Vec3::new(1.0, -59.0, 0.5))),
        ]
    };
    let mut landed = [None; 3];
    for _ in 0..60 {
        server.tick();
        for (slot, uid) in uids.into_iter().enumerate() {
            for island in server.world.islands.iter() {
                if dim_of(island.id) == DimId::Nether
                    && let Some(public) = island.region.entities.public_at(uid)
                {
                    landed[slot] = Some(public.position);
                }
            }
        }
        if landed.iter().all(Option::is_some) {
            break;
        }
    }
    assert!(
        landed.iter().all(Option::is_some),
        "矿车、船、箭都到了下界：{landed:?}"
    );
}

#[test]
fn an_end_gateway_loads_a_distant_same_dimension_exit_for_a_player() {
    let mut server = Harness::new_islands(2, 0);
    let client = server.join_and_settle("Kitten");
    player_mut(&mut server, client.id).permission_level = 4;
    let at = BlockPos::new(2, -60, 0);
    let exit = BlockPos::new(1008, -60, -16);
    let destination = Vec3::new(1008.5, -60.0, -15.5);
    let frames = run(
        &mut server,
        &client,
        "setblock 2 -60 0 minecraft:end_gateway",
    );
    let data = frames_with_id(&frames, clientbound::BLOCK_ENTITY_DATA);
    assert!(!data.is_empty(), "折跃门提供初始方块实体数据");
    let updated = run(
        &mut server,
        &client,
        "data merge block 2 -60 0 {exit_portal:[I;1008,-60,-16],ExactTeleport:1b}",
    );
    assert!(
        !frames_with_id(&updated, clientbound::BLOCK_ENTITY_DATA).is_empty(),
        "修改折跃门重发标签"
    );
    let before = region_of(&mut server, client.id);
    assert_eq!(before.chunks.block(at), Some(blocks::END_GATEWAY));
    assert!(!before.chunks.is_loaded(exit.chunk()));
    server.move_to_position(&client, Vec3::new(2.5, -60.0, 0.5));
    let mut frames = Vec::new();
    for _ in 0..80 {
        server.tick();
        frames.extend(client.take_frames());
        if player_mut(&mut server, client.id).position() == destination {
            break;
        }
    }
    assert_eq!(player_mut(&mut server, client.id).position(), destination);
    assert_eq!(dim_of_player(&server, client.id), DimId::Overworld);
    assert!(frames_with_id(&frames, clientbound::RESPAWN).is_empty());
    assert!(!frames_with_id(&frames, clientbound::BLOCK_EVENT).is_empty());
    let position = frames_with_id(&frames, clientbound::PLAYER_POSITION);
    let body = &position.last().expect("收到落点位置包").body;
    let relative = i32::from_be_bytes(body[body.len() - 4..].try_into().unwrap());
    assert_eq!(relative, 0xf8);
    assert!(
        server
            .world
            .islands
            .island_of_chunk_in(DimId::Overworld, exit.chunk())
            .is_some()
    );
}

#[test]
fn an_unlinked_end_gateway_builds_a_return_gate_and_persists_the_link() {
    use mc_bamboo_blocks::behaviour::misc::end_gateway::EndGatewayBlockEntity;

    let (mut server, client) = precise_world();
    run(
        &mut server,
        &client,
        "execute in minecraft:the_end run tp @s 94.5 90 0.5",
    );
    for _ in 0..64 {
        if dim_of_player(&server, client.id) == DimId::End {
            break;
        }
        server.tick();
    }
    assert_eq!(dim_of_player(&server, client.id), DimId::End);
    let entry = BlockPos::new(96, 90, 0);
    load_in(&mut server, DimId::End, entry.chunk());
    let region = region_holding(&mut server, DimId::End, entry.chunk());
    {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        assert!(world.set_block_and_update(entry, BlockState(blocks::END_GATEWAY)));
    }
    crate::player_move::place_player(
        region_of(&mut server, client.id),
        client.id,
        Vec3::new(96.5, 90.0, 0.5),
    );
    for _ in 0..200 {
        server.tick();
        if player_mut(&mut server, client.id).position().x > 600.0 {
            break;
        }
    }
    let position = player_mut(&mut server, client.id).position();
    assert!(position.x > 600.0, "到达外岛：{position:?}");
    let source = region_holding(&mut server, DimId::End, entry.chunk());
    let (Some(exit), false) = source
        .block_entities
        .get::<EndGatewayBlockEntity>(entry)
        .expect("入口仍存在")
        .exit()
    else {
        panic!("入口应保存查到的非精确出口");
    };
    let encoded = crate::region::block_entity_cell::read(source, entry).expect("可保存入口");
    let rebuilt = EndGatewayBlockEntity::read(entry, &encoded);
    assert_eq!(rebuilt.exit(), (Some(exit), false));
    let target = region_holding(&mut server, DimId::End, exit.chunk());
    assert_eq!(
        target
            .block_entities
            .get::<EndGatewayBlockEntity>(exit)
            .expect("外岛生成返回门")
            .exit(),
        (Some(entry), false)
    );
    assert_eq!(target.chunks.block(exit.above()), Some(blocks::BEDROCK));
}

#[test]
fn a_gateway_stops_a_pearl_at_its_exit_and_a_wither_cannot_use_it() {
    use mc_bamboo_blocks::{
        behaviour::misc::end_gateway::EndGatewayBlockEntity,
        entity::{
            KindPublic,
            thrown_egg::{EggShot, ThrowableKind},
        },
    };

    let (mut server, client) = precise_world();
    let gate = BlockPos::new(2, -58, 0);
    let wither_gate = BlockPos::new(12, -58, 0);
    let exit = BlockPos::new(180, -58, 0);
    let exit_point = Vec3::new(180.5, -58.0, 0.5);
    let (pearl, wither) = {
        let region = region_of(&mut server, client.id);
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        for at in [gate, wither_gate] {
            assert!(world.set_block_and_update(at, BlockState(blocks::END_GATEWAY)));
            world
                .with_block_entity::<EndGatewayBlockEntity, _>(at, |gateway, _| {
                    gateway.set_exit(exit, true);
                })
                .unwrap();
        }
        world.set_block_and_update(gate.east(), BlockState(blocks::BEDROCK));
        let pearl = world.spawn_egg_shot(&EggShot {
            position: Vec3::new(2.25, -57.5, 0.5),
            direction: Vec3::new(1.0, 0.0, 0.0),
            power: 0.45,
            uncertainty: 0.0,
            projectile: ThrowableKind::EnderPearl,
            source_movement: None,
            owner: Some(client.id.0),
            owner_uuid: None,
            item: mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::ENDER_PEARL, 1),
        });
        let wither = world.spawn_entity(Entity::by_mob_type(
            MobType::Wither,
            Vec3::new(12.5, -58.0, 0.5),
        ));
        (pearl, wither)
    };
    for _ in 0..64 {
        server.tick();
        let landed = server
            .world
            .islands
            .parked()
            .find_map(|island| island.region.entities.public_at(pearl))
            .filter(|public| public.position == exit_point);
        if let Some(public) = landed {
            let KindPublic::Egg(egg) = &public.kind else {
                panic!("珍珠类型不变")
            };
            assert_eq!(public.delta, Vec3::default());
            assert_eq!((public.yaw, egg.x_rot), (0.0, 0.0));
            let source = region_of(&mut server, client.id);
            assert!(source.entities.public_at(wither).is_some());
            assert!(
                !source
                    .block_entities
                    .get::<EndGatewayBlockEntity>(wither_gate)
                    .expect("凋灵旁的折跃门")
                    .is_cooling_down()
            );
            assert!(
                source.players[&client.id].position().x < 10.0,
                "传送的是珍珠本体"
            );
            return;
        }
    }
    panic!("珍珠未到达出口");
}

#[test]
fn a_ridden_boat_goes_through_an_end_gateway_with_its_player() {
    use mc_bamboo_blocks::behaviour::misc::end_gateway::EndGatewayBlockEntity;

    let mut server = Harness::new_islands(2, 0);
    let client = server.join_and_settle("Kitten");
    let gate = BlockPos::new(8, -60, 0);
    let exit = BlockPos::new(640, -59, 0);
    let boat = {
        let region = region_of(&mut server, client.id);
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        assert!(world.set_block_and_update(gate, BlockState(blocks::END_GATEWAY)));
        world
            .with_block_entity::<EndGatewayBlockEntity, _>(gate, |gateway, _| {
                gateway.set_exit(exit, true);
            })
            .unwrap();
        let boat = world.spawn_entity(Entity::boat(
            mc_bamboo_data::registries::entity_type::OAK_BOAT,
            Vec3::new(8.5, -60.0, 0.5),
        ));
        crate::riding::mount(region, client.id, boat);
        boat
    };
    let mut teleports = Vec::new();
    for _ in 0..80 {
        server.tick();
        teleports.extend(
            frames_with_id(&client.take_frames(), clientbound::TELEPORT_ENTITY)
                .into_iter()
                .cloned(),
        );
        let region = region_of(&mut server, client.id);
        let player = &region.players[&client.id];
        assert_eq!(player.riding.vehicle, Some(boat));
        if player.chunk_pos() == exit.chunk() && region.chunks.is_loaded(exit.chunk()) {
            let public = region.entities.public_at(boat).expect("乘客和船在同一个岛");
            assert_eq!(public.chunk_position(), exit.chunk());
            // 官方 `teleportSameDimension` 的 `sendTeleportTransitionToPlayers`：乘客收到这条
            // 船的一份 `teleport_entity`，位置是出口（绝对），`Relative.DELTA ∪ ROTATION`，
            // 速度和朝向的增量都是零。
            // Vanilla `sendTeleportTransitionToPlayers`: the passenger gets one
            // `teleport_entity` for the boat at the exit (absolute) with
            // `Relative.DELTA ∪ ROTATION` and zero motion and rotation deltas.
            let mut expected = Vec::new();
            mc_bamboo_protocol::packet::ClientboundPacket::write_body(
                &mc_bamboo_protocol::packet::play::TeleportEntity {
                    entity_id: boat,
                    position: public.position,
                    delta: Vec3::default(),
                    y_rot: 0.0,
                    x_rot: 0.0,
                    relatives: 0xf8,
                    on_ground: false,
                },
                &mut expected,
            );
            let bodies: Vec<_> = teleports.iter().map(|frame| &frame.body).collect();
            assert_eq!(bodies, [&expected]);
            return;
        }
    }
    panic!("载具和玩家没到达出口");
}

/// 定期存盘（快照）排队写盘的同时就把这一列的传送门记进索引，后续不再变脏直接卸载时，
/// 即使写盘还没落到磁盘也不会丢门或读到旧盘。
///
/// A periodic snapshot records the chunk's portals in the index as soon as it
/// is queued, so a subsequent unload without further edits never misses the
/// index or reads stale disk before the write lands.
#[test]
fn a_snapshot_save_and_clean_unload_keep_portals_in_the_index() {
    use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

    let tmp = super::tests::D6TempDir::new("portal-snapshot-index");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let (mut server, _client) = precise_world();
    server.world.master.world_dir = Some(tmp.0.clone());
    server
        .world
        .master
        .host
        .set_io(ChunkIo::open(&dir).unwrap());
    server.world.master.host.hold_paced_writes(true);

    let chunk = ChunkPos::new(20, 0);
    server.world.master.host.set_reclaim_delay(0);
    load_in(&mut server, DimId::Overworld, chunk);
    let island_id = server
        .world
        .islands
        .island_of_chunk_in(DimId::Overworld, chunk)
        .expect("区块已加载");
    let base_x = chunk.x * 16 + 4;
    let mut expected = Vec::new();
    {
        let region = &mut server.world.islands.get_mut(island_id).unwrap().region;
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let portal = mc_bamboo_blocks::state::BlockState(mc_bamboo_data::blocks::NETHER_PORTAL)
            .with(
                mc_bamboo_blocks::state::HORIZONTAL_AXIS,
                mc_bamboo_core::Axis::X,
            );
        for dx in 0..2 {
            for dy in 0..3 {
                let pos = BlockPos::new(base_x + dx, -60 + dy, 4);
                world.set_block(pos, portal, 18);
                expected.push(pos);
            }
        }
    }
    expected.sort();

    // 触发定期快照存盘（写盘被 hold_paced_writes 拦着，盘上还没有这份数据）。
    // Trigger a periodic snapshot save (disk writes are held, so the disk does
    // not have this chunk yet).
    {
        let mut islands: Vec<_> = server
            .world
            .islands
            .all_mut()
            .into_iter()
            .filter(|island| dim_of(island.id) == DimId::Overworld)
            .collect();
        server
            .world
            .master
            .host
            .save_loaded_dirty(&mut islands, 6000, true, true);
    }
    let mut indexed = server
        .world
        .master
        .host
        .indexed_portals_for_test(chunk)
        .expect("快照存盘后传送门已进索引")
        .to_vec();
    indexed.sort();
    assert_eq!(indexed, expected);

    // 不再改动直接卸载。 / Unload without any further modification.
    server.world.force_chunk_in(DimId::Overworld, chunk, false);
    for _ in 0..120 {
        server.tick();
        if server
            .world
            .islands
            .island_of_chunk_in(DimId::Overworld, chunk)
            .is_none()
        {
            break;
        }
    }
    assert!(
        server
            .world
            .islands
            .island_of_chunk_in(DimId::Overworld, chunk)
            .is_none(),
        "区块已卸载"
    );
    let mut after = server
        .world
        .master
        .host
        .unloaded_portals(Some(&tmp.0), chunk);
    after.sort();
    assert_eq!(after, expected);
}

/// 没有磁盘 IO 时卸载带门的区块，`Event::Returned` 也会立刻把它的传送门记进索引。
///
/// Even without disk IO, unloading a chunk with a portal records its portals
/// in the index immediately on `Event::Returned`.
#[test]
fn unloading_a_portal_chunk_without_disk_io_records_it_in_the_index() {
    let (mut server, _client) = precise_world();
    let chunk = ChunkPos::new(20, 0);
    server.world.master.host.set_reclaim_delay(0);
    load_in(&mut server, DimId::Overworld, chunk);
    let island_id = server
        .world
        .islands
        .island_of_chunk_in(DimId::Overworld, chunk)
        .expect("区块已加载");
    let base_x = chunk.x * 16 + 4;
    let mut expected = Vec::new();
    {
        let region = &mut server.world.islands.get_mut(island_id).unwrap().region;
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let portal = mc_bamboo_blocks::state::BlockState(mc_bamboo_data::blocks::NETHER_PORTAL)
            .with(
                mc_bamboo_blocks::state::HORIZONTAL_AXIS,
                mc_bamboo_core::Axis::X,
            );
        for dx in 0..2 {
            for dy in 0..3 {
                let pos = BlockPos::new(base_x + dx, -60 + dy, 4);
                world.set_block(pos, portal, 18);
                expected.push(pos);
            }
        }
    }
    expected.sort();
    server.world.force_chunk_in(DimId::Overworld, chunk, false);
    for _ in 0..120 {
        server.tick();
        if server
            .world
            .islands
            .island_of_chunk_in(DimId::Overworld, chunk)
            .is_none()
        {
            break;
        }
    }
    assert!(
        server
            .world
            .islands
            .island_of_chunk_in(DimId::Overworld, chunk)
            .is_none(),
        "区块已卸载"
    );
    let mut indexed = server
        .world
        .master
        .host
        .indexed_portals_for_test(chunk)
        .expect("无盘卸载也要进索引")
        .to_vec();
    indexed.sort();
    assert_eq!(indexed, expected);
}

/// 传送门链接缓存「缓存 = 不缓存」对照测试：在随机多门布局（含单区块独门、多门竞争、
/// 半径边缘、跨区块门、空段、新点门、拆门、换轴、改边界）下，两种路径的解析结果逐项相同。
///
/// Equivalence test for the portal link cache: across random portal layouts
/// (isolated single-chunk portals, competing portals, radius-edge portals,
/// chunk-straddling portals, empty sections, plus lighting, breaking, axis
/// flips, and border shrinks), cached and uncached resolutions match
/// item-for-item.
#[test]
fn portal_link_cache_matches_uncached_on_random_layouts() {
    use mc_bamboo_blocks::{
        entity::JavaRandom,
        state::{BlockState, HORIZONTAL_AXIS},
    };
    use mc_bamboo_core::Axis;

    let place_portal =
        |server: &mut Harness, dim: DimId, base: BlockPos, axis: Axis, width: i32, height: i32| {
            let portal = BlockState(blocks::NETHER_PORTAL).with(HORIZONTAL_AXIS, axis);
            let obsidian = BlockState(blocks::OBSIDIAN);
            for along in -1..=width {
                for up in -1..=height {
                    let pos = match axis {
                        Axis::X => base.offset(along, up, 0),
                        _ => base.offset(0, up, along),
                    };
                    let state = if along == -1 || along == width || up == -1 || up == height {
                        obsidian
                    } else {
                        portal
                    };
                    let Some(island) = server.world.islands.island_of_chunk_in(dim, pos.chunk())
                    else {
                        continue;
                    };
                    let region = &mut server.world.islands.get_mut(island).unwrap().region;
                    let (mut level, ticks) = region.block_level();
                    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
                    world.set_block(pos, state, 18);
                }
            }
        };

    let clear_portal =
        |server: &mut Harness, dim: DimId, base: BlockPos, axis: Axis, width: i32, height: i32| {
            let air = BlockState(blocks::AIR);
            for along in 0..width {
                for up in 0..height {
                    let pos = match axis {
                        Axis::X => base.offset(along, up, 0),
                        _ => base.offset(0, up, along),
                    };
                    let Some(island) = server.world.islands.island_of_chunk_in(dim, pos.chunk())
                    else {
                        continue;
                    };
                    let region = &mut server.world.islands.get_mut(island).unwrap().region;
                    let (mut level, ticks) = region.block_level();
                    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
                    world.set_block(pos, air, 18);
                }
            }
        };

    let mut random = JavaRandom::new(0x5EED_CAFE_1234);

    for &(from, to, min_y, radius) in &[
        (DimId::Overworld, DimId::Nether, 4, 16),
        (DimId::Nether, DimId::Overworld, -60, 128),
    ] {
        let (mut server, client) = precise_world();
        // 预先加载一片区域，确保所有查询都能当场解析（不返回 Wait）。
        let chunk_span = if to == DimId::Nether { 4 } else { 10 };
        for cx in -chunk_span..=chunk_span {
            for cz in -chunk_span..=chunk_span {
                load_in(&mut server, to, ChunkPos::new(cx, cz));
            }
        }
        // 在随机位置放 6 座传送门（包括跨区块的、不同大小和轴向的）。
        let mut placed = Vec::new();
        for index in 0..6 {
            let (bx, bz) = if index == 0 {
                // 刻意放一座跨区块边界的门（x=15..17）。
                (15, 4)
            } else if index == 1 {
                // 刻意放一座孤立单区块门，覆盖 Unique 快路径。
                (-40, -40)
            } else {
                let bound = if to == DimId::Nether { 48 } else { 120 };
                (
                    random.next_int_bounded(bound * 2) - bound,
                    random.next_int_bounded(bound * 2) - bound,
                )
            };
            let by = min_y + 4 + random.next_int_bounded(16);
            let axis = if random.next_boolean() {
                Axis::X
            } else {
                Axis::Z
            };
            let width = 2 + random.next_int_bounded(2);
            let height = 3 + random.next_int_bounded(2);
            let base = BlockPos::new(bx, by, bz);
            place_portal(&mut server, to, base, axis, width, height);
            placed.push((base, axis, width, height));
        }

        let check_queries = |server: &mut Harness, random: &mut JavaRandom, count: usize| {
            for i in 0..count {
                // 前几个专门瞄准孤立门 (-40,-40) 附近，确保命中 Unique；其余随机分布。
                let (tx, ty, tz) = if i < 16 {
                    (
                        -40 + random.next_int_bounded(7) - 3,
                        min_y + 4 + random.next_int_bounded(12),
                        -40 + random.next_int_bounded(7) - 3,
                    )
                } else {
                    let span = radius.min(48);
                    (
                        random.next_int_bounded(span * 2) - span,
                        min_y + 4 + random.next_int_bounded(20),
                        random.next_int_bounded(span * 2) - span,
                    )
                };
                let entry_axis = if random.next_boolean() {
                    Axis::X
                } else {
                    Axis::Z
                };
                let relative = Vec3::new(
                    random.next_double(),
                    random.next_double(),
                    random.next_double() - 0.5,
                );
                let trip = super::portal_landing::PortalTrip {
                    from,
                    to,
                    target: BlockPos::new(tx, ty, tz),
                    entry_axis,
                    relative,
                    dimensions: (0.6, 1.8),
                    // 旁观者不自动建新门，便于同一状态下逐项对照缓存与不缓存。
                    spectator: true,
                };
                let cached = server.world.resolve_nether_portal_with_cache(trip, true);
                let uncached = server.world.resolve_nether_portal_with_cache(trip, false);
                assert_eq!(
                    cached, uncached,
                    "dim={to:?} query#{i} target={:?} 缓存与不缓存不一致",
                    trip.target
                );
            }
        };

        // 1) 初始随机布局（第一遍建缓存，第二遍大量命中）。
        check_queries(&mut server, &mut random, 120);
        assert!(
            server.world.master.portal_links.len_for(to) > 0,
            "链接缓存应当已有条目"
        );

        // 2) 中途在 (-38, min_y+6, -40) 点一座更近的门，缓存必须失效并改选新门。
        let newer = BlockPos::new(-38, min_y + 6, -40);
        place_portal(&mut server, to, newer, Axis::Z, 2, 3);
        check_queries(&mut server, &mut random, 80);

        // 3) 拆掉那座新门，再把旧门换轴（X <-> Z），缓存必须再次失效。
        clear_portal(&mut server, to, newer, Axis::Z, 2, 3);
        let (base, axis, w, h) = placed[1];
        let flipped = if axis == Axis::X { Axis::Z } else { Axis::X };
        clear_portal(&mut server, to, base, axis, w, h);
        place_portal(&mut server, to, base, flipped, w, h);
        check_queries(&mut server, &mut random, 80);

        // 4) 缩小世界边界把外侧的门排除，缓存必须因边界变化而失效。
        run(&mut server, &client, "worldborder set 40");
        server.tick();
        check_queries(&mut server, &mut random, 80);
    }
}

/// 刷怪塔式反复过门的微基准（`--ignored --nocapture` 在 release 下量缓存前后对比）。
///
/// Mob-farm repeated portal resolution microbenchmark (run in release with
/// `--ignored --nocapture` to compare cached vs uncached cost).
#[test]
#[ignore]
fn bench_portal_link_cache_mob_farm() {
    use std::time::Instant;

    use mc_bamboo_blocks::state::{BlockState, HORIZONTAL_AXIS};
    use mc_bamboo_core::Axis;

    const ITERS: usize = 20_000;

    for &(label, from, to, min_y) in &[
        (
            "Overworld->Nether (r=16)",
            DimId::Overworld,
            DimId::Nether,
            4,
        ),
        (
            "Nether->Overworld (r=128)",
            DimId::Nether,
            DimId::Overworld,
            -60,
        ),
    ] {
        let (mut server, _client) = precise_world();
        let span = if to == DimId::Nether { 3 } else { 10 };
        for cx in -span..=span {
            for cz in -span..=span {
                load_in(&mut server, to, ChunkPos::new(cx, cz));
            }
        }
        // 在 (0, min_y+4, 0) 建一座 2x3 出口门。
        let portal = BlockState(blocks::NETHER_PORTAL).with(HORIZONTAL_AXIS, Axis::X);
        let obsidian = BlockState(blocks::OBSIDIAN);
        for dx in -1..=2 {
            for dy in -1..=3 {
                let pos = BlockPos::new(dx, min_y + 4 + dy, 0);
                let state = if dx == -1 || dx == 2 || dy == -1 || dy == 3 {
                    obsidian
                } else {
                    portal
                };
                let island = server
                    .world
                    .islands
                    .island_of_chunk_in(to, pos.chunk())
                    .unwrap();
                let region = &mut server.world.islands.get_mut(island).unwrap().region;
                let (mut level, ticks) = region.block_level();
                let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
                world.set_block(pos, state, 18);
            }
        }
        let trip = super::portal_landing::PortalTrip {
            from,
            to,
            target: BlockPos::new(1, min_y + 4, 0),
            entry_axis: Axis::X,
            relative: Vec3::new(0.5, 0.0, 0.0),
            dimensions: (0.6, 1.8),
            spectator: false,
        };
        // 预热。
        let expected = server.world.resolve_nether_portal_with_cache(trip, true);
        assert!(matches!(
            expected,
            super::portal_landing::PortalExit::Ready { .. }
        ));

        let t0 = Instant::now();
        for _ in 0..ITERS {
            let got = server.world.resolve_nether_portal_with_cache(trip, false);
            assert_eq!(got, expected);
        }
        let uncached_ns = t0.elapsed().as_nanos() as f64 / ITERS as f64;

        let t1 = Instant::now();
        for _ in 0..ITERS {
            let got = server.world.resolve_nether_portal_with_cache(trip, true);
            assert_eq!(got, expected);
        }
        let cached_ns = t1.elapsed().as_nanos() as f64 / ITERS as f64;

        eprintln!(
            "[portal-cache-bench] {label}: uncached={uncached_ns:.1} ns/op, cached={cached_ns:.1} ns/op, speedup={:.2}x",
            uncached_ns / cached_ns
        );
    }
}

/// 入口和出口下界门轴不同（转角 90°）时，到达后的速度也跟着转 90°（`Relative.DELTA` 含
/// `ROTATE_DELTA`）。
///
/// When entry and exit nether portals lie on perpendicular axes (a 90° turn),
/// arrival rotates the entity's velocity by 90° (`Relative.DELTA` includes
/// `ROTATE_DELTA`).
#[test]
fn nether_portal_arrival_rotates_velocity_by_90_degrees() {
    let (mut server, client) = precise_world();
    // 主世界建 X 轴门，下界建 Z 轴门，确保过门转角为 90°。
    // Build an X-axis portal in the overworld and a Z-axis one in the nether
    // so crossing turns by 90°.
    build_overworld_portal(&mut server, client.id);
    load_in(&mut server, DimId::Nether, ChunkPos::new(0, 0));
    {
        let region = region_holding(&mut server, DimId::Nether, ChunkPos::new(0, 0));
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let portal = BlockState(blocks::NETHER_PORTAL).with(
            mc_bamboo_blocks::state::HORIZONTAL_AXIS,
            mc_bamboo_core::Axis::Z,
        );
        for z in -1..=2 {
            for y in 63..=67 {
                let pos = BlockPos::new(0, y, z);
                let frame = z == -1 || z == 2 || y == 63 || y == 67;
                let state = if frame {
                    BlockState(blocks::OBSIDIAN)
                } else {
                    portal
                };
                world.set_block(pos, state, 18);
            }
        }
    }
    let arrow = {
        let region = region_of(&mut server, client.id);
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let mut entity = Entity::arrow(Vec3::new(1.0, -59.0, 0.5));
        entity.delta = Vec3::new(0.0, 0.0, 1.0);
        world.spawn_entity(entity)
    };
    let mut arrived = None;
    for _ in 0..60 {
        server.tick();
        for island in server.world.islands.iter() {
            if dim_of(island.id) == DimId::Nether
                && let Some(public) = island.region.entities.public_at(arrow)
            {
                arrived = Some(public.delta);
            }
        }
        if arrived.is_some() {
            break;
        }
    }
    let delta = arrived.expect("箭应该穿过传送门到达下界");
    // 原速度朝 +Z，转 90° 后应朝 -X（箭头速度每刻有阻力，仍以 -X 为主、Z 接近 0）。
    // Original velocity along +Z turns 90° to -X (drag still leaves -X dominant).
    assert!(delta.x < -0.5, "速度应转到 -X：{delta:?}");
    assert!(delta.z.abs() < 0.05, "原 +Z 分量应转成 0：{delta:?}");
    let id = client.id;
    client.take_frames();
    let region = region_of(&mut server, id);
    region.move_player(id, Vec3::new(0.5, -60.0, 0.5));
    let player = region.players.get_mut(&id).unwrap();
    player.yaw = 160.0;
    player.pitch = 12.0;
    player.motion.delta = Vec3::new(0.0, 0.25, 1.0);
    crate::nether_portal::send_player_through(region, id, BlockPos::new(0, -60, 0), false);
    server.world.process_transits();
    let target = region_of(&mut server, id);
    assert_eq!(target.dim, DimId::Nether);
    target.links.flush();
    let frames = client.take_frames();
    let positions = frames_with_id(&frames, clientbound::PLAYER_POSITION);
    assert_eq!(positions.len(), 1);
    let mut packet = mc_bamboo_protocol::codec::Reader::new(&positions[0].body);
    packet.varint().unwrap();
    packet.bytes(24).unwrap();
    assert_eq!(packet.bytes(24).unwrap(), &[0; 24]);
    assert_eq!(packet.f32(), Ok(90.0));
    assert_eq!(packet.f32(), Ok(0.0));
    assert_eq!(packet.i32(), Ok(0x1f8));
    let player = &target.players[&id];
    assert_eq!((player.yaw, player.pitch), (250.0, 12.0));
    assert_eq!(player.motion.delta.x, -1.0);
    assert_eq!(player.motion.delta.y, 0.25);
    assert!(player.motion.delta.z.abs() < 1.0e-6);
}

/// 风弹、旋风弹、凋灵之首和潜影弹都会调用方块内碰撞（`applyEffectsFromBlocks`），
/// 穿过下界传送门后到达下界。羊驼唾沫在官方 26.3 字节码里不调 `applyEffectsFromBlocks`，
/// 碰到非空气方块直接消失。
///
/// Wind charges, breeze wind charges, wither skulls and shulker bullets call
/// `applyEffectsFromBlocks` and cross nether portals into the nether. In
/// vanilla 26.3 bytecode `LlamaSpit.tick` never calls `applyEffectsFromBlocks`
/// and discards on non-air blocks.
#[test]
fn wind_charge_wither_skull_and_shulker_bullet_go_through_nether_portal() {
    use mc_bamboo_blocks::entity::{
        EntityKind,
        spit::SpitShot,
        wind_charge::{WindChargeShot, WindChargeVariant},
        wither_skull::WitherSkullShot,
    };

    let (mut server, client) = precise_world();
    run(&mut server, &client, "difficulty normal");
    build_overworld_portal(&mut server, client.id);
    let (wind, breeze, skull, bullet, spit) = {
        let region = region_of(&mut server, client.id);
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);

        let mut wind = Entity::wind_charge(&WindChargeShot {
            position: Vec3::new(0.5, -59.0, -0.5),
            direction: Vec3::new(0.0, 0.0, 1.0),
            power: 0.5,
            uncertainty: 0.0,
            variant: WindChargeVariant::Player,
            owner: None,
            owner_uuid: None,
        });
        wind.delta = Vec3::new(0.0, 0.0, 0.5);
        let wind = world.spawn_entity(wind);

        let mut breeze = Entity::wind_charge(&WindChargeShot {
            position: Vec3::new(1.5, -59.0, -0.5),
            direction: Vec3::new(0.0, 0.0, 1.0),
            power: 0.5,
            uncertainty: 0.0,
            variant: WindChargeVariant::Breeze,
            owner: None,
            owner_uuid: None,
        });
        breeze.delta = Vec3::new(0.0, 0.0, 0.5);
        let breeze = world.spawn_entity(breeze);

        let mut skull = Entity::wither_skull(&WitherSkullShot {
            position: Vec3::new(1.0, -59.5, -0.5),
            direction: Vec3::new(0.0, 0.0, 1.0),
            dangerous: false,
            owner: None,
            owner_uuid: None,
            owner_y_rot: 0.0,
            owner_x_rot: 0.0,
        });
        skull.delta = Vec3::new(0.0, 0.0, 0.5);
        let skull = world.spawn_entity(skull);

        let mut bullet = Entity::new(
            EntityKind::ShulkerBullet(Box::default()),
            Vec3::new(1.0, -58.5, -0.2),
        );
        bullet.delta = Vec3::new(0.0, 0.0, 0.4);
        let bullet = world.spawn_entity(bullet);

        let mut spit = Entity::llama_spit(&SpitShot {
            owner_position: Vec3::new(1.0, -59.0, 0.5),
            owner_body_yaw: 0.0,
            owner_width: 0.9,
            owner_eye_height: 1.77,
            owner_uuid: [0; 16],
            target: Vec3::new(1.0, -59.0, 2.0),
        });
        spit.position = Vec3::new(1.0, -59.0, 0.5);
        spit.old_position = spit.position;
        spit.delta = Vec3::new(0.0, 0.0, 0.2);
        let spit = world.spawn_entity(spit);

        (wind, breeze, skull, bullet, spit)
    };
    let mut landed = [None; 4];
    let mut spit_in_nether = false;
    for _ in 0..60 {
        server.tick();
        for island in server.world.islands.iter() {
            if dim_of(island.id) != DimId::Nether {
                continue;
            }
            for (slot, uid) in [wind, breeze, skull, bullet].into_iter().enumerate() {
                if let Some(public) = island.region.entities.public_at(uid) {
                    landed[slot] = Some(public.position);
                }
            }
            if island.region.entities.public_at(spit).is_some() {
                spit_in_nether = true;
            }
        }
        if landed.iter().all(Option::is_some) {
            break;
        }
    }
    for (name, pos) in ["风弹", "旋风弹", "凋灵之首", "潜影弹"]
        .into_iter()
        .zip(landed)
    {
        assert!(pos.is_some(), "{name} 应该穿过下界传送门到达下界");
    }
    assert!(
        !spit_in_nether,
        "官方 26.3 羊驼唾沫不调 applyEffectsFromBlocks，不应穿过传送门"
    );
}

/// 矿车载着玩家过下界传送门：矿车和玩家一起到达下界，玩家走玩家换维度路径（收到重生包和
/// 过门音效），到达后仍然骑在矿车里，且收到配对包和 `set_passengers`。
///
/// A minecart carrying a player through a nether portal brings the player
/// along via the player dimension-change path (respawn packet and portal
/// sound), keeps them mounted on arrival, and pairs the cart with
/// `set_passengers`.
#[test]
fn a_minecart_carrying_a_player_crosses_a_nether_portal_together() {
    let (mut server, client) = precise_world();
    build_overworld_portal(&mut server, client.id);
    let cart = {
        let region = region_of(&mut server, client.id);
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.spawn_entity(Entity::minecart(
            mc_bamboo_blocks::entity::minecart::MinecartKind::Rideable,
            Vec3::new(0.5, -60.0, 0.5),
        ))
    };
    crate::riding::mount(region_of(&mut server, client.id), client.id, cart);
    assert_eq!(
        player_mut(&mut server, client.id).riding.vehicle,
        Some(cart)
    );
    client.take_frames();

    let mut frames = Vec::new();
    let mut arrived = false;
    for _ in 0..80 {
        server.tick();
        frames.extend(client.take_frames());
        if dim_of_player(&server, client.id) == DimId::Nether {
            arrived = true;
            // 再推进两刻让新维度的实体跟踪完成配对并保持骑乘。
            // Tick twice more so entity tracking pairs the cart and riding holds.
            server.tick();
            frames.extend(client.take_frames());
            server.tick();
            frames.extend(client.take_frames());
            break;
        }
    }
    assert!(arrived, "玩家应该跟着矿车一起到达下界");
    let respawns = frames_with_id(&frames, clientbound::RESPAWN);
    assert_eq!(respawns.len(), 1, "玩家应走换维度路径收到一次重生包");
    assert_eq!(
        respawn_of(respawns[0]),
        ("minecraft:the_nether".to_owned(), 3)
    );
    assert!(
        !frames_with_id(&frames, clientbound::LEVEL_EVENT).is_empty(),
        "玩家乘客过下界门应收到过门音效"
    );
    assert!(
        !frames_with_id(&frames, clientbound::SET_PASSENGERS).is_empty(),
        "新维度配对时应发送 set_passengers 让客户端重新上车"
    );
    let region = region_of(&mut server, client.id);
    assert!(
        region.entities.public_at(cart).is_some(),
        "矿车应该在玩家所在的下界岛上"
    );
    assert_eq!(
        region.players.get(&client.id).unwrap().riding.vehicle,
        Some(cart),
        "到达下界后玩家应该仍然骑在矿车上"
    );
    assert_eq!(
        crate::riding::passengers(region, cart),
        vec![client.id.0],
        "矿车乘客名单应该含这名玩家"
    );
    assert!(
        crate::riding::check_consistency(region).is_empty(),
        "骑乘关系必须双向一致"
    );
}

/// 换维度不重启客户端加载计时（官方只在进服和重生时设 60）；无敌窗口靠
/// `isChangingDimension`：跨维度传送确认之前，末影珍珠以外的伤害都挡掉、传送门冷却不走；
/// 确认（id 对上）之后两样都恢复。改坏确认见 [`Motion::arrive_in_dimension`] 的单测。
///
/// A dimension change does not restart the client-load timer (vanilla sets it to 60 only on
/// joining and respawning); the invulnerable window comes from `isChangingDimension`: until the
/// cross-dimension teleport is confirmed every damage but the ender pearl's is blocked and the
/// portal cooldown stands still; the confirmation with the matching id ends both.
///
/// [`Motion::arrive_in_dimension`]: crate::player_move::Motion::arrive_in_dimension
#[test]
fn changing_dimension_blocks_damage_until_the_teleport_is_confirmed() {
    use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource};

    let (mut server, client) = precise_world();
    let id = client.id;
    run(&mut server, &client, "gamemode survival");
    assert!(!player_mut(&mut server, id).teleport.changing_dimension);
    run(
        &mut server,
        &client,
        "execute in minecraft:the_nether run tp @s 8.5 70 8.5",
    );
    assert_eq!(dim_of_player(&server, id), DimId::Nether);
    let player = player_mut(&mut server, id);
    assert!(player.motion.client_loaded(), "换维度不重启加载计时");
    assert!(player.teleport.changing_dimension);
    player.health.invulnerable_time = 0;
    player.health.damage_cooldown = 0;
    player.portal.cooldown = 5;
    let health = player.health.health;

    let region = region_of(&mut server, id);
    let generic = DamageSource::environment(DamageKind::Generic);
    assert!(!crate::player_hurt::hurt_player(
        region, id, generic, 2.0, &mut None
    ));
    assert_eq!(
        region.players[&id].health.health, health,
        "换维度途中不吃伤害"
    );
    crate::nether_portal::tick_players(region);
    assert_eq!(region.players[&id].portal.cooldown, 5, "换维度途中冷却不走");
    let pearl = DamageSource::environment(DamageKind::EnderPearl);
    assert!(crate::player_hurt::hurt_player(
        region, id, pearl, 2.0, &mut None
    ));
    assert_eq!(
        region.players[&id].health.health,
        health - 2.0,
        "末影珍珠照吃"
    );

    // 确认一次旧的传送 id 不算数。 / A stale teleport id does not count.
    let player = &region.players[&id];
    let (latest, at) = (
        player.teleport.latest_id,
        player.teleport.awaiting_position.expect("等着确认"),
    );
    let rotation = (player.yaw, player.pitch);
    crate::player_move::on_accept_teleportation(region, id, latest - 1, at, rotation);
    assert!(region.players[&id].teleport.changing_dimension);
    crate::player_move::on_accept_teleportation(region, id, latest, at, rotation);
    let player = region.players.get_mut(&id).expect("玩家在");
    assert!(!player.teleport.changing_dimension, "确认之后换维度结束");
    // 末影珍珠那一下留下的受击冷却清掉。 / Clear the ender pearl hit's damage cooldown.
    player.health.damage_cooldown = 0;
    let health = player.health.health;
    assert!(crate::player_hurt::hurt_player(
        region, id, generic, 2.0, &mut None
    ));
    assert_eq!(region.players[&id].health.health, health - 2.0);
    crate::nether_portal::tick_players(region);
    assert_eq!(region.players[&id].portal.cooldown, 4, "确认之后冷却照走");
}

#[test]
fn a_villager_releases_only_matching_pois_in_the_remembered_dimension() {
    use mc_bamboo_blocks::entity::{
        ctx::PreciseCtx,
        mob::{
            brain::memory::{MemoryType, MemoryValue},
            villager,
        },
    };
    use mc_bamboo_protocol::components::value::GlobalPos;

    let (mut server, _) = precise_world();
    let chunk = ChunkPos::new(0, 0);
    load_in(&mut server, DimId::Nether, chunk);
    let home = mc_bamboo_data::poi::poi_type_id("home").unwrap();
    let bed = BlockPos::new(1, 55, 2);
    let other = bed.offset(1, 0, 0);
    for dim in [DimId::Nether, DimId::Overworld] {
        let poi = &mut region_holding(&mut server, dim, chunk).poi;
        for pos in [bed, other] {
            poi.add(pos, home);
            assert!(poi.take(|_| true, |_, p| p == pos, pos, 1).is_some());
        }
    }
    let (mut level, ticks) = region_holding(&mut server, DimId::Nether, chunk).block_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    let mut source = Entity::by_mob_type(MobType::Villager, Vec3::default());
    let mut ctx = PreciseCtx::new(&mut world, source.id);
    source.with_mob(|me, mob| {
        let brain = mob.brain.as_mut().unwrap();
        for (memory, pos) in [(MemoryType::Home, bed), (MemoryType::MeetingPoint, other)] {
            brain.memories.set(
                memory,
                MemoryValue::GlobalPos(GlobalPos {
                    dimension: DimId::Overworld.key().into(),
                    pos,
                }),
            );
        }
        villager::release_all_pois(me, mob, &mut ctx);
    });
    server.tick();
    let tickets = |region: &Region| [region.poi.free_tickets(bed), region.poi.free_tickets(other)];
    assert_eq!(
        tickets(region_holding(&mut server, DimId::Nether, chunk)),
        [0, 0]
    );
    assert_eq!(
        tickets(region_holding(&mut server, DimId::Overworld, chunk)),
        [1, 0]
    );
}

#[test]
fn a_remembered_poi_ticket_survives_a_cold_column_release() {
    use mc_bamboo_blocks::entity::mob::villager::RememberedPoi;
    use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

    let dir = super::tests::D6TempDir::new("cold-poi-ticket");
    let disk = WorldDir::new(&dir.0);
    disk.create_layout().unwrap();
    let (mut server, _client) = precise_world();
    server
        .world
        .master
        .host
        .set_io(ChunkIo::open(&disk).unwrap());
    server.world.master.host.set_reclaim_delay(0);
    let chunk = ChunkPos::new(20, 0);
    let pos = BlockPos::new(324, -60, 2);
    let home = mc_bamboo_data::poi::poi_type_id("home").unwrap();
    load_in(&mut server, DimId::Overworld, chunk);
    let region = region_holding(&mut server, DimId::Overworld, chunk);
    let (mut level, ticks) = region.block_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    let head = mc_bamboo_data::poi::POI_TYPES[usize::from(home)].states[0];
    world.set_block(pos, BlockState(head), 18);
    assert!(world.poi_take(pos, 1 << home));
    server.world.force_chunk_in(DimId::Overworld, chunk, false);
    for _ in 0..120 {
        server.tick();
        if server
            .world
            .islands
            .island_of_chunk_in(DimId::Overworld, chunk)
            .is_none()
        {
            break;
        }
    }
    assert!(
        server
            .world
            .islands
            .island_of_chunk_in(DimId::Overworld, chunk)
            .is_none()
    );
    server
        .world
        .master
        .pending_poi_releases
        .push(RememberedPoi {
            dimension: DimId::Overworld,
            pos,
            mask: 1 << home,
        });
    for _ in 0..120 {
        server.tick();
        if server.world.master.pending_poi_releases.is_empty() {
            break;
        }
    }
    assert!(server.world.master.pending_poi_releases.is_empty());
    assert_eq!(
        region_holding(&mut server, DimId::Overworld, chunk)
            .poi
            .free_tickets(pos),
        1
    );
}

#[test]
fn stopping_a_potential_job_search_releases_the_remembered_column() {
    use mc_bamboo_blocks::entity::{
        ctx::PreciseCtx,
        mob::brain::{
            Activity,
            memory::{MemoryType, MemoryValue},
        },
    };
    use mc_bamboo_protocol::components::value::GlobalPos;

    let (mut server, _) = precise_world();
    let chunk = ChunkPos::new(0, 0);
    load_in(&mut server, DimId::Nether, chunk);
    let pos = BlockPos::new(1, 55, 2);
    let home = mc_bamboo_data::poi::poi_type_id("home").unwrap();
    let poi = &mut region_holding(&mut server, DimId::Overworld, chunk).poi;
    poi.add(pos, home);
    assert!(poi.take(|_| true, |_, p| p == pos, pos, 1).is_some());

    let (mut level, ticks) = region_holding(&mut server, DimId::Nether, chunk).block_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    let mut source = Entity::by_mob_type(MobType::Villager, Vec3::new(9.5, 65.0, 9.5));
    let mut ctx = PreciseCtx::new(&mut world, source.id);
    source.with_mob(|me, mob| {
        let mut brain = mob.brain.take().unwrap();
        brain.memories.set(
            MemoryType::PotentialJobSite,
            MemoryValue::GlobalPos(GlobalPos {
                dimension: DimId::Overworld.key().into(),
                pos,
            }),
        );
        brain.set_active_activity_if_possible(Activity::Idle);
        brain.tick(me, mob, &mut ctx);
        assert!(
            brain
                .running_names()
                .iter()
                .any(|name| name == "GoToPotentialJobSite")
        );
        brain.stop_all(me, mob, &mut ctx);
        assert!(!brain.memories.has(MemoryType::PotentialJobSite));
    });
    server.tick();
    assert_eq!(
        region_holding(&mut server, DimId::Overworld, chunk)
            .poi
            .free_tickets(pos),
        1
    );
}

#[test]
fn a_stalled_pearl_island_keeps_its_ticket_until_the_next_simulation_tick() {
    use mc_bamboo_blocks::entity::{
        EntityKind,
        thrown_egg::{EggShot, ThrowableKind},
    };
    use mc_bamboo_protocol::item::ItemStack;
    use mc_bamboo_world::ticket::TicketType;

    let mut server = Harness::new_islands(2, 2);
    let client = server.join_and_settle("Kitten");
    player_mut(&mut server, client.id).permission_level = 4;
    let chunk = ChunkPos::new(0, 0);
    load_in(&mut server, DimId::Overworld, chunk);
    let region = region_of(&mut server, client.id);
    let mut pearl = Entity::thrown_egg(&EggShot {
        position: Vec3::new(5.5, 90.0, 5.5),
        direction: Vec3::default(),
        power: 0.0,
        uncertainty: 0.0,
        projectile: ThrowableKind::EnderPearl,
        source_movement: None,
        owner: Some(client.id.0),
        owner_uuid: Some(*client.uuid.as_bytes()),
        item: ItemStack::new(mc_bamboo_data::items::ENDER_PEARL, 1),
    });
    let EntityKind::Egg(egg) = &mut pearl.kind else {
        unreachable!()
    };
    egg.no_gravity = true;
    let uid = region.entities.spawn(pearl);
    crate::ender_pearl::register(region, client.id, uid);
    server.tick();
    run(
        &mut server,
        &client,
        "execute in minecraft:the_nether run tp @s 8.5 100 8.5",
    );
    let away = server
        .world
        .islands
        .island_of_chunk_in(DimId::Overworld, chunk)
        .unwrap();
    assert_ne!(Some(away), server.world.islands.island_of_player(client.id));
    let remaining = |server: &Harness| {
        server
            .tickets()
            .tickets_at(chunk)
            .into_iter()
            .find(|t| t.ty == TicketType::EnderPearl)
            .map(|t| t.ticks_left)
    };
    let initial = remaining(&server);
    let mut counts = vec![initial];
    server.world.stall_island(away, 1, 45);
    for _ in 0..45 {
        server.tick();
        assert!(!server.world.islands.is_parked(away));
        counts.push(remaining(&server));
    }
    server.tick();
    let region = region_holding(&mut server, DimId::Overworld, chunk);
    let still_alive = region.entities.get(uid).is_some();
    assert!(initial.is_some() && still_alive);
    assert!(counts.iter().all(Option::is_some));
    let renewals: Vec<_> = counts.windows(2).filter(|pair| pair[1] > pair[0]).collect();
    assert_eq!(renewals.len(), 1);
    assert!(renewals[0][0].is_some_and(|left| left <= 3));
    assert!(
        player_mut(&mut server, client.id)
            .ender_pearls
            .contains(uid)
    );
}
#[test]
fn a_cross_dimension_pearl_returns_its_online_owner_to_the_impact() {
    use mc_bamboo_blocks::entity::thrown_egg::{EggShot, ThrowableKind};
    use mc_bamboo_protocol::item::ItemStack;
    for (to, parallel) in [
        (DimId::Nether, false),
        (DimId::Nether, true),
        (DimId::Overworld, true),
    ] {
        let mut server = if parallel {
            Harness::new_islands(2, 2)
        } else {
            Harness::new_loaded_with_drive(2, IslandDrive::Lockstep)
        };
        let client = server.join_and_settle("Kitten");
        player_mut(&mut server, client.id).permission_level = 4;
        run(&mut server, &client, "gamemode survival");
        let chunk = ChunkPos::new(0, 0);
        load_in(&mut server, DimId::Overworld, chunk);
        let shot = EggShot {
            position: Vec3::new(5.5, 65.0, 5.5),
            direction: Vec3::default(),
            power: 0.0,
            uncertainty: 0.0,
            projectile: ThrowableKind::EnderPearl,
            source_movement: None,
            owner: Some(client.id.0),
            owner_uuid: Some(*client.uuid.as_bytes()),
            item: ItemStack::new(mc_bamboo_data::items::ENDER_PEARL, 1),
        };
        let mut pearl = Entity::thrown_egg(&shot);
        pearl.portal_cooldown = 7;
        pearl.delta = Vec3::new(0.0, -2.0, 0.0);
        run(
            &mut server,
            &client,
            &format!("execute in {} run tp @s 1608.5 70 1608.5 77 13", to.key()),
        );
        assert_eq!(dim_of_player(&server, client.id), to);
        confirm_latest_teleport(&mut server, &client);
        server.tick();
        assert_ne!(
            server.world.islands.island_of_player(client.id),
            server
                .world
                .islands
                .island_of_chunk_in(DimId::Overworld, chunk)
        );
        let owner = player_mut(&mut server, client.id);
        owner.health.invulnerable_time = 0;
        owner.health.damage_cooldown = 0;
        owner.motion.fall_distance = 19.0;
        let health = owner.health.health;
        let origin = owner.position();
        server
            .world
            .master
            .global
            .rules_mut()
            .assign(mc_bamboo_data::gamerules::SPAWN_MOBS, "true");
        server.world.publish_global();
        let region = region_holding(&mut server, DimId::Overworld, chunk);
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.set_block(BlockPos::new(5, 63, 5), BlockState(blocks::STONE), 18);
        let id = world.spawn_entity(pearl);
        // 32 组传送粒子后该种子的首个 nextFloat 小于 0.05。 / The first float after the portal particles rolls a mite.
        world.with_entity_mut(id, &mut |e| {
            e.random = mc_bamboo_blocks::entity::JavaRandom::new(10)
        });
        world.tick_entities();
        assert!(world.entity(id).is_none());
        let effects = world.into_effects();
        crate::interaction::send_effects(region, None, &effects);
        server.world.process_transits();
        assert_eq!(dim_of_player(&server, client.id), DimId::Overworld);
        let player = player_mut(&mut server, client.id);
        assert_eq!(player.position(), shot.position);
        assert_eq!((player.yaw, player.pitch), (77.0, 13.0));
        assert_eq!(player.health.health, health - 5.0);
        assert_eq!(player.motion.fall_distance, 0.0);
        assert_eq!(player.motion.delta, Vec3::default());
        assert_eq!(player.portal.cooldown, 10);
        let mites: Vec<_> = server
            .world
            .islands
            .parked()
            .flat_map(|i| {
                i.region
                    .entities
                    .uids_of_type(mc_bamboo_data::registries::entity_type::ENDERMITE)
                    .map(move |uid| (i.region.dim, i.region.entities.get(uid).unwrap()))
            })
            .collect();
        assert_eq!(mites.len(), 1);
        assert_eq!(
            (mites[0].0, mites[0].1.position, mites[0].1.y_rot),
            (DimId::Overworld, origin, 77.0)
        );
    }
}
fn hovering_pearl(region: &mut Region, owner: &Client, position: Vec3) -> i32 {
    use mc_bamboo_blocks::entity::{
        EntityKind,
        thrown_egg::{EggShot, ThrowableKind},
    };
    let mut pearl = Entity::thrown_egg(&EggShot {
        position,
        direction: Vec3::default(),
        power: 0.0,
        uncertainty: 0.0,
        projectile: ThrowableKind::EnderPearl,
        source_movement: None,
        owner: Some(owner.id.0),
        owner_uuid: Some(*owner.uuid.as_bytes()),
        item: mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::ENDER_PEARL, 1),
    });
    let EntityKind::Egg(egg) = &mut pearl.kind else {
        unreachable!()
    };
    egg.no_gravity = true;
    region.entities.spawn(pearl)
}

#[test]
fn the_remote_pearl_owner_must_have_seen_the_credits_to_leave_the_end() {
    let (mut server, client) = precise_world();
    let chunk = ChunkPos::new(0, 0);
    load_in(&mut server, DimId::End, chunk);
    let region = region_holding(&mut server, DimId::End, chunk);
    let uid = hovering_pearl(region, &client, Vec3::new(5.5, 180.0, 5.5));
    crate::end_portal::send_entity_through(region, uid);
    server.tick();
    assert!(
        region_holding(&mut server, DimId::End, chunk)
            .entities
            .get(uid)
            .is_some()
    );
    player_mut(&mut server, client.id)
        .carried_save
        .set_seen_credits(true);
    let region = region_holding(&mut server, DimId::End, chunk);
    crate::end_portal::send_entity_through(region, uid);
    for _ in 0..64 {
        server.tick();
        if server
            .world
            .islands
            .parked()
            .any(|i| i.region.dim == DimId::Overworld && i.region.entities.public_at(uid).is_some())
        {
            break;
        }
    }
    assert!(server.world.islands.parked().any(|i| i.region.dim == DimId::Overworld && i.region.entities.public_at(uid).is_some()));
    server.world.collect_pearl_events();
    let (dim, chunk) = server.world.master.pearl_tickets.location(uid).unwrap();
    assert_eq!(dim, DimId::Overworld);
    let pearl = region_holding(&mut server, dim, chunk)
        .entities
        .get(uid)
        .unwrap();
    assert!(
        matches!(&pearl.kind,mc_bamboo_blocks::entity::EntityKind::Egg(egg) if egg.owner_uuid == Some(*client.uuid.as_bytes()))
    );
    assert!(
        server
            .tickets()
            .tickets_at(chunk)
            .iter()
            .any(|t| t.ty == mc_bamboo_world::ticket::TicketType::Portal)
    );
    assert!(
        player_mut(&mut server, client.id)
            .ender_pearls
            .contains(uid)
    );
}
#[test]
fn remote_pearl_round_trips_through_logout_and_login() {
    use mc_bamboo_storage::{chunk_io::ChunkIo, player_data::PlayerData, world_dir::WorldDir};
    for parallel in [false, true] {
        let tmp = super::tests::D6TempDir::new("remote-owned-pearl");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let (mut server, client) = if parallel {
            let mut server = Harness::new_islands(2, 2);
            let client = server.join_and_settle("Kitten");
            player_mut(&mut server, client.id).permission_level = 4;
            (server, client)
        } else {
            precise_world()
        };
        server
            .world
            .master
            .host
            .set_io(ChunkIo::open(&dir).unwrap());
        let chunk = ChunkPos::new(0, 0);
        load_in(&mut server, DimId::Overworld, chunk);
        let pos = Vec3::new(6.5, 82.0, 7.5);
        let uid = hovering_pearl(region_of(&mut server, client.id), &client, pos);
        let values = vec![("example:owner".into(), mc_bamboo_nbt::Tag::Long(32))];
        region_of(&mut server, client.id)
            .entities
            .persistent_data_mut()
            .insert(uid, values.clone());
        server.tick();
        run(
            &mut server,
            &client,
            "execute in minecraft:the_nether run tp @s 8.5 100 8.5",
        );
        assert_eq!(dim_of_player(&server, client.id), DimId::Nether);
        let uuid = region_holding(&mut server, DimId::Overworld, chunk)
            .entities
            .public_at(uid)
            .unwrap()
            .uuid;
        run(
            &mut server,
            &client,
            "data modify storage test:pearls saved set from entity @s ender_pearls",
        );
        let nbt = server
            .world
            .master
            .global
            .command_storage
            .get("test:pearls");
        let recorded = mc_bamboo_blocks::archive::field(&nbt, "saved").cloned();
        server.world.save_all_players();
        let auto = PlayerData::from_gzip(
            server
                .world
                .master
                .host
                .pending_player(&client.uuid.to_string())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(auto.ender_pearls.len(), 1);
        assert!(
            matches!(recorded,Some(mc_bamboo_nbt::Tag::List(ref tags)) if tags.len() == 1 && crate::ender_pearl::read_tag(&tags[0]).is_some_and(|pearl| (pearl.dim,pearl.row.public.uuid) == (DimId::Overworld,uuid)))
        );
        let saved = crate::ender_pearl::read_tag(&auto.ender_pearls[0]).unwrap();
        assert_eq!(saved.data.as_ref(), Some(&values));
        assert_eq!(
            (saved.dim, saved.row.public.uuid, saved.row.public.position),
            (DimId::Overworld, uuid, pos)
        );
        if parallel {
            let pearl_island = server
                .world
                .islands
                .island_of_chunk_in(DimId::Overworld, chunk)
                .unwrap();
            assert_ne!(
                server.world.islands.island_of_player(client.id),
                Some(pearl_island)
            );
            server.world.stall_island(pearl_island, 1, 5);
            server.tick();
            assert!(!server.world.islands.is_parked(pearl_island));
            server.leave(&client);
            server.tick();
            assert!(server.world.islands.island_of_player(client.id).is_some());
            for _ in 0..16 {
                server.tick();
                if server.world.islands.island_of_player(client.id).is_none() {
                    break;
                }
            }
            assert!(server.world.islands.island_of_player(client.id).is_none());
        } else {
            server.world.on_leave(client.id);
        }
        let bytes = server
            .world
            .master
            .host
            .pending_player(&client.uuid.to_string())
            .map(<[u8]>::to_vec)
            .unwrap_or_else(|| std::fs::read(dir.player_dat(&client.uuid.to_string())).unwrap());
        let saved = PlayerData::from_gzip(&bytes).unwrap();
        assert_eq!(saved.ender_pearls, auto.ender_pearls);
        assert!(
            region_holding(&mut server, DimId::Overworld, chunk)
                .entities
                .get(uid)
                .is_none()
        );
        let rejoin = server.join_uuid_with_data("Kitten", client.uuid, Some(bytes));
        for _ in 0..8 {
            server.tick();
        }
        assert_eq!(dim_of_player(&server, rejoin.id), DimId::Nether);
        let known = &player_mut(&mut server, rejoin.id).ender_pearls;
        assert_eq!(known.len(), 1);
        let new_id = known.iter().next().unwrap();
        assert_ne!(new_id, uid);
        let entities = &region_holding(&mut server, DimId::Overworld, chunk).entities;
        assert_eq!(entities.persistent_data().get(&new_id), Some(&values));
        let pearl = entities.get(new_id).unwrap();
        assert_eq!((pearl.uuid, pearl.position), (uuid, pos));
        assert!(
            server
                .tickets()
                .tickets_at(chunk)
                .iter()
                .any(|t| t.ty == mc_bamboo_world::ticket::TicketType::EnderPearl)
        );
        assert!(
            matches!(&pearl.kind,mc_bamboo_blocks::entity::EntityKind::Egg(egg) if egg.owner == Some(rejoin.id.0) && egg.owner_uuid == Some(*client.uuid.as_bytes()))
        );
    }
}

#[test]
fn dead_remote_pearl_owner_uses_the_owner_rule_and_credits_state() {
    let (mut server, client) = precise_world();
    let chunk = ChunkPos::new(0, 0);
    load_in(&mut server, DimId::Overworld, chunk);
    let uid = hovering_pearl(
        region_of(&mut server, client.id),
        &client,
        Vec3::new(4.5, 131.0, 5.5),
    );
    server.tick();
    run(
        &mut server,
        &client,
        "execute in minecraft:the_nether run tp @s 8.5 100 8.5",
    );
    for (won, vanish, alive) in [
        (false, false, true),
        (true, true, true),
        (false, true, false),
    ] {
        let region = region_of(&mut server, client.id);
        let player = region.players.get_mut(&client.id).unwrap();
        player.dead = true;
        player.won_game = won;
        crate::ender_pearl::remove_dead_owners_pearls(region, vanish);
        server.world.process_transits();
        assert_eq!(
            player_mut(&mut server, client.id)
                .ender_pearls
                .contains(uid),
            alive
        );
        assert_eq!(
            region_holding(&mut server, DimId::Overworld, chunk)
                .entities
                .public_at(uid)
                .is_some(),
            alive
        );
    }
}

#[test]
fn removing_or_replacing_the_saved_owner_changes_the_pearl_registration() {
    let (mut server, first) = precise_world();
    let second = server.join_and_settle("Birch");
    let uid = hovering_pearl(
        region_of(&mut server, first.id),
        &first,
        Vec3::new(6.5, 145.0, 7.5),
    );
    server.tick();
    let uuid = uuid::Uuid::from_bytes(
        region_of(&mut server, first.id)
            .entities
            .public_at(uid)
            .unwrap()
            .uuid,
    );
    run(
        &mut server,
        &first,
        &format!("data remove entity {uuid} Owner"),
    );
    assert!(!player_mut(&mut server, first.id).ender_pearls.contains(uid));
    let ints: Vec<_> = second
        .uuid
        .as_bytes()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| i32::from_be_bytes(*b).to_string())
        .collect();
    run(
        &mut server,
        &first,
        &format!("data merge entity {uuid} {{Owner:[I;{}]}}", ints.join(",")),
    );
    assert!(
        player_mut(&mut server, second.id)
            .ender_pearls
            .contains(uid)
    );
}

#[test]
fn a_pearl_in_transit_no_longer_renews_the_source_ticket() {
    use crate::dimension_change::{DimensionTransition, TransitTarget};
    let mut server = Harness::new_islands(2, 2);
    let client = server.join_and_settle("Kitten");
    let chunk = ChunkPos::new(0, 0);
    for dim in [DimId::Overworld, DimId::Nether] {
        load_in(&mut server, dim, chunk);
    }
    let uid = hovering_pearl(
        region_of(&mut server, client.id),
        &client,
        Vec3::new(6.5, 140.0, 6.5),
    );
    server.tick();
    let source = server.world.islands.island_of_player(client.id).unwrap();
    let destination = server
        .world
        .islands
        .island_of_chunk_in(DimId::Nether, chunk)
        .unwrap();
    server.world.stall_island(destination, 1, 50);
    server.tick();
    let region = region_of(&mut server, client.id);
    crate::dimension_change::send_entity(
        region,
        uid,
        DimId::Nether,
        TransitTarget::Exact(DimensionTransition::absolute(
            Vec3::new(4.5, 130.0, 4.5),
            0.0,
            0.0,
        )),
    );
    server.world.process_transits();
    assert!(
        server
            .world
            .master
            .dim_transits
            .departures
            .iter()
            .any(|d| d.rows.iter().any(|r| r.public.uid == uid))
    );
    server.world.stall_island(source, 1, 45);
    for _ in 0..42 {
        server.tick();
    }
    assert!(
        !server
            .tickets()
            .tickets_at(chunk)
            .iter()
            .any(|t| t.ty == mc_bamboo_world::ticket::TicketType::EnderPearl)
    );
}

#[test]
fn a_remote_pearl_impact_requires_a_live_awake_connected_owner() {
    use mc_bamboo_blocks::entity::thrown_egg::{PearlEvent, PearlLanding};

    let (mut server, client) = precise_world();
    let chunk = ChunkPos::new(0, 0);
    load_in(&mut server, DimId::Overworld, chunk);
    run(
        &mut server,
        &client,
        "execute in minecraft:the_nether run tp @s 12.5 70 12.5",
    );
    let initial = player_mut(&mut server, client.id).position();
    for (alive, awake, connected) in [
        (false, true, true),
        (true, false, true),
        (true, true, false),
    ] {
        let region = region_of(&mut server, client.id);
        let owner = region.players.get_mut(&client.id).unwrap();
        owner.dead = !alive;
        owner.sleep = (!awake).then_some(crate::sleep::Sleeping {
            pos: BlockPos::new(12, 70, 12),
            counter: 1,
        });
        if !connected {
            region.links.remove(client.id);
        }
        let health = owner.health.health;
        let cooldown = owner.portal.cooldown;
        let pearl = region_holding(&mut server, DimId::Overworld, chunk);
        pearl.entities.pearl_events.push(PearlEvent::Impact {
            owner: *client.uuid.as_bytes(),
            landing: PearlLanding {
                position: Vec3::new(7.5, 65.0, 7.5),
                portal_cooldown: true,
                endermite: true,
            },
        });
        server.world.process_transits();
        assert_eq!(dim_of_player(&server, client.id), DimId::Nether);
        let owner = player_mut(&mut server, client.id);
        assert_eq!(
            (owner.position(), owner.health.health, owner.portal.cooldown),
            (initial, health, cooldown)
        );
        assert!(server.world.islands.parked().all(|i| {
            i.region
                .entities
                .uids_of_type(mc_bamboo_data::registries::entity_type::ENDERMITE)
                .next()
                .is_none()
        }));
    }
}

#[test]
fn a_pearl_impact_follows_the_owners_earlier_dimension_request() {
    use crate::dimension_change::{DimensionTransition, TransitTarget};
    use mc_bamboo_blocks::entity::thrown_egg::{PearlEvent, PearlLanding};

    let (mut server, client) = precise_world();
    let chunk = ChunkPos::new(0, 0);
    load_in(&mut server, DimId::Nether, chunk);
    let region = region_of(&mut server, client.id);
    crate::dimension_change::request(
        region,
        client.id,
        DimId::Nether,
        TransitTarget::Exact(DimensionTransition::absolute(
            Vec3::new(5.0, 72.0, 5.0),
            61.0,
            12.0,
        )),
    );
    let pos = Vec3::new(7.5, 85.0, 7.5);
    region.entities.pearl_events.push(PearlEvent::Impact {
        owner: *client.uuid.as_bytes(),
        landing: PearlLanding {
            position: pos,
            portal_cooldown: false,
            endermite: false,
        },
    });
    server.world.process_transits();
    assert_eq!(dim_of_player(&server, client.id), DimId::Overworld);
    let owner = player_mut(&mut server, client.id);
    assert_eq!(
        (owner.position(), owner.yaw, owner.pitch),
        (pos, 61.0, 12.0)
    );
}

fn hit_with_entity_pearl(region: &mut Region, owner: [u8; 16], position: Vec3) {
    use mc_bamboo_blocks::entity::thrown_egg::{PearlEvent, PearlLanding};
    region.entities.pearl_events.push(PearlEvent::Impact {
        owner,
        landing: PearlLanding {
            position,
            portal_cooldown: true,
            endermite: true,
        },
    });
}

#[test]
fn entity_pearl_moves_the_boat_and_sends_an_absolute_transition_to_its_rider() {
    use mc_bamboo_data::registries::entity_type;
    use mc_bamboo_protocol::packet::{ClientboundPacket, play::TeleportEntity};

    let (mut server, client) = precise_world();
    let region = region_of(&mut server, client.id);
    let start = Vec3::new(1.5, -60.0, 1.5);
    let pos = Vec3::new(6.5, -58.0, 5.25);
    let mut vehicle = Entity::boat(entity_type::OAK_BOAT, start);
    vehicle.y_rot = 45.0;
    vehicle.delta = Vec3::new(1.0, -2.0, 3.0);
    vehicle.on_ground = true;
    vehicle.fall_distance = 12.5;
    let boat = region.entities.spawn(vehicle);
    crate::riding::mount(region, client.id, boat);
    let rider = region.players[&client.id].position();
    let uuid = region.entities.public_at(boat).unwrap().uuid;
    hit_with_entity_pearl(region, uuid, pos);
    server.world.process_transits();

    let region = region_of(&mut server, client.id);
    let owner = region.entities.get(boat).unwrap();
    assert_eq!((owner.position, owner.old_position), (pos, pos));
    assert_eq!(
        (owner.delta, owner.fall_distance, owner.portal_cooldown),
        (Vec3::default(), 0.0, 0)
    );
    assert!(owner.on_ground);
    assert_eq!(
        region.players[&client.id].position(),
        pos.add(rider.subtract(start))
    );
    assert!(
        region
            .entities
            .uids_of_type(entity_type::ENDERMITE)
            .next()
            .is_none()
    );
    region.links.flush();
    let frames = client.take_frames();
    let packets = frames_with_id(&frames, clientbound::TELEPORT_ENTITY);
    let mut expected = Vec::new();
    TeleportEntity {
        entity_id: boat,
        position: pos,
        delta: Vec3::default(),
        y_rot: 45.0,
        x_rot: 0.0,
        relatives: 0,
        on_ground: true,
    }
    .write_body(&mut expected);
    assert_eq!(packets.len(), 1);
    assert_eq!(packets[0].body, expected);
    assert_eq!(frames_with_id(&frames, clientbound::SOUND).len(), 1);
}

#[test]
fn entity_pearl_checks_sleep_and_portal_rules_and_resets_living_impulse() {
    let (mut server, client) = precise_world();
    let chunk = ChunkPos::new(0, 0);
    load_in(&mut server, DimId::Nether, chunk);
    let region = region_of(&mut server, client.id);
    let start = Vec3::new(1.5, -60.0, 1.5);
    let pos = Vec3::new(6.5, 70.0, 5.25);
    let mut villager = region
        .entities
        .prepare(Entity::by_mob_type(MobType::Villager, start));
    villager.y_rot = 60.0;
    villager.fall_distance = 10.0;
    let mob = villager.kind.mob_mut().unwrap();
    mob.x_rot = 12.0;
    mob.impulse_impact = Some(start);
    mob.impulse_grace_time = 23;
    mob.villager.sleeping_pos = Some(BlockPos::containing(start));
    mob.villager.sleeping = true;
    let health = mob.health;
    let uid = region.entities.add(villager);
    let uuid = region.entities.public_at(uid).unwrap().uuid;
    hit_with_entity_pearl(region, uuid, pos);
    server.world.process_transits();
    let region = region_of(&mut server, client.id);
    assert_eq!(region.entities.public_at(uid).unwrap().position, start);
    region.entities.with_mut(uid, |entity| {
        let mob = entity.kind.mob_mut().unwrap();
        mob.villager.sleeping_pos = None;
        mob.villager.sleeping = false;
    });
    let boss = region
        .entities
        .spawn(Entity::by_mob_type(MobType::Wither, start));
    let boss_uuid = region.entities.public_at(boss).unwrap().uuid;
    let target = region_holding(&mut server, DimId::Nether, chunk);
    hit_with_entity_pearl(target, boss_uuid, pos);
    hit_with_entity_pearl(target, uuid, pos);
    server.world.process_transits();
    let region = region_of(&mut server, client.id);
    assert_eq!(region.entities.public_at(boss).unwrap().position, start);
    assert!(region.entities.public_at(uid).is_none());
    let owner = region_holding(&mut server, DimId::Nether, chunk)
        .entities
        .get(uid)
        .unwrap();
    let mob = owner.kind.mob().unwrap();
    assert_eq!((owner.position, owner.y_rot, mob.x_rot), (pos, 60.0, 12.0));
    assert_eq!(
        (owner.delta, owner.fall_distance, mob.health),
        (Vec3::default(), 0.0, health)
    );
    assert_eq!((mob.impulse_impact, mob.impulse_grace_time), (None, 0));
}

#[test]
fn portal_travel_for_falling_blocks_tnt_and_experience_orbs() {
    use mc_bamboo_blocks::entity::EntityKind;
    for dim in [DimId::Nether, DimId::End] {
        let (mut server, client) = precise_world();
        if dim == DimId::Nether {
            build_overworld_portal(&mut server, client.id);
        }
        let ids = {
            let region = region_of(&mut server, client.id);
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            let y = if dim == DimId::End {
                world.set_block(BlockPos::new(0, -59, 0), BlockState(blocks::END_PORTAL), 18);
                -59
            } else {
                -58
            };
            let pos = Vec3::new(0.5, f64::from(y), 0.5);
            [
                world.spawn_entity(Entity::falling_block(
                    BlockPos::new(0, y, 0),
                    BlockState(blocks::SAND),
                )),
                world.spawn_entity(Entity::primed_tnt(pos, 0.0)),
                world.spawn_entity(Entity::experience_orb(pos, 3)),
            ]
        };
        let mut landed = [false; 3];
        for _ in 0..60 {
            server.tick();
            for island in server
                .world
                .islands
                .iter()
                .filter(|island| dim_of(island.id) == dim)
            {
                for (n, uid) in ids.iter().enumerate() {
                    if !landed[n]
                        && let Some(entity) = island.region.entities.get(*uid)
                    {
                        match (n, entity.kind) {
                            (0, EntityKind::FallingBlock(block)) => {
                                assert!(block.state.is(blocks::SAND));
                                assert_eq!(block.time, 1);
                            }
                            (1, EntityKind::Tnt(tnt)) => {
                                assert!(tnt.used_portal);
                                assert_eq!(tnt.fuse, 79);
                            }
                            (2, EntityKind::ExperienceOrb(orb)) => assert_eq!(orb.value, 3),
                            _ => panic!("wrong traveler"),
                        }
                        landed[n] = true;
                    }
                }
            }
            if landed.iter().all(|v| *v) {
                break;
            }
        }
        assert_eq!(landed, [true; 3], "{dim:?}");
    }
}

#[test]
fn pearl_snapshot_and_data_command_interleave_dimensions_in_bucket_order() {
    for parallel in [false, true] {
        let (mut server, client) = if parallel {
            let mut server = Harness::new_islands(2, 2);
            let client = server.join_and_settle("Pearls");
            player_mut(&mut server, client.id).permission_level = 4;
            (server, client)
        } else {
            precise_world()
        };
        let spawn = |region: &mut Region, bucket: i32| {
            let ids = region.entities.ids_handle();
            let mut next = ids.peek();
            while (next ^ (next >> 16)) & 15 != bucket {
                next += 1;
            }
            ids.allocate_many(next - ids.peek());
            let uid = hovering_pearl(region, &client, Vec3::new(6.5 + bucket as f64, 82.0, 7.5));
            assert_eq!(uid, next);
            uid
        };
        let chunk = ChunkPos::new(0, 0);
        load_in(&mut server, DimId::Overworld, chunk);
        let a = spawn(region_of(&mut server, client.id), 2);
        let b = spawn(region_of(&mut server, client.id), 0);
        server.tick();
        run(
            &mut server,
            &client,
            "execute in minecraft:the_nether run tp @s 8.5 100 8.5",
        );
        load_in(&mut server, DimId::Nether, chunk);
        let c = spawn(region_of(&mut server, client.id), 1);
        server.tick();
        run(
            &mut server,
            &client,
            "data modify storage test:pearls saved set from entity @s ender_pearls",
        );
        let nbt = server
            .world
            .master
            .global
            .command_storage
            .get("test:pearls");
        let Some(mc_bamboo_nbt::Tag::List(recorded)) =
            mc_bamboo_blocks::archive::field(&nbt, "saved")
        else {
            panic!("missing pearl list")
        };
        let order = server.world.snapshot_owned_pearls(client.id);
        assert_eq!(order, [b, c, a]);
        let saved = &player_mut(&mut server, client.id).saved_ender_pearls;
        assert_eq!(saved, recorded);
        let dims: Vec<_> = saved
            .iter()
            .map(|tag| crate::ender_pearl::read_tag(tag).unwrap().dim)
            .collect();
        assert_eq!(dims, [DimId::Overworld, DimId::Nether, DimId::Overworld]);
    }
}
