//! 末地传送门、出生平台、回程和片尾（多维度设计稿 8.1、8.2）的测试。每个测试都带改坏确认
//! （[`TransitBreak`]）。
//!
//! Tests for end portals, the spawn platform, the way back and the credits
//! (dimension design 8.1, 8.2), each with a break-it check.

use mc_bamboo_advancements::AdvancementTree;
use mc_bamboo_blocks::{
    BlockState,
    entity::{Entity, mob::MobType},
};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::{blocks, items, packets::play::clientbound};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{ClientCommandKind, GameEvent, PlayRequest},
};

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

/// 玩家现在在哪个维度（按他所在的岛）；不在任何岛上时是 `None`（片尾中）。
fn dim_of_player(server: &Harness, id: PlayerId) -> Option<DimId> {
    server.world.islands.island_of_player(id).map(dim_of)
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

/// 发一条命令、推进一刻，返回这一刻收到的帧。
fn run(server: &mut Harness, client: &Client, command: &str) -> Vec<Frame> {
    client.take_frames();
    server.request(client, PlayRequest::unsigned_command(command.to_owned()));
    server.tick();
    client.take_frames()
}

/// 在 `region` 里写一个方块（标志 18：不通知邻居、不掉落）。
fn put(region: &mut Region, pos: BlockPos, state: u32) {
    let (mut level, ticks) = region.block_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    world.set_block(pos, BlockState(state), 18);
}

/// 帧里的游戏事件编号。
fn game_events(frames: &[Frame]) -> Vec<u8> {
    frames_with_id(frames, clientbound::GAME_EVENT)
        .into_iter()
        .map(|frame| frame.body[0])
        .collect()
}

/// 推进到玩家到了维度 `dim`（最多 `ticks` 刻），返回到没到。
fn tick_until_in(server: &mut Harness, id: PlayerId, dim: DimId, ticks: usize) -> bool {
    for _ in 0..ticks {
        server.tick();
        if dim_of_player(server, id) == Some(dim) {
            return true;
        }
    }
    false
}

/// 这名玩家完成了进度 `id` 没有。
fn done(player: &Player, id: &str) -> bool {
    let tree = AdvancementTree::global();
    let index = tree
        .index(id)
        .unwrap_or_else(|| panic!("没有 {id} 这个进度"));
    player
        .advancements
        .progress
        .get(&index)
        .is_some_and(|progress| progress.is_done())
}

/// 主世界 (0, -60, 0) 放一格末地传送门（区块里随之有一个 `minecraft:end_portal` 方块实体，
/// `EndPortalBlock` 是 `BaseEntityBlock`），玩家走进去。
///
/// Put an end portal at overworld (0, -60, 0), with its
/// `minecraft:end_portal` block entity (`EndPortalBlock` is a
/// `BaseEntityBlock`), and walk the player in.
fn walk_into_overworld_portal(server: &mut Harness, client: &Client) {
    let region = region_of(server, client.id);
    put(region, BlockPos::new(0, -60, 0), blocks::END_PORTAL);
    let portal_entity = region
        .chunks
        .chunk(ChunkPos::new(0, 0))
        .block_entities()
        .any(|entity| {
            entity.kind == mc_bamboo_data::registries::block_entity_type::END_PORTAL
                && (entity.x, entity.y, entity.z) == (0, -60, 0)
        });
    assert!(portal_entity, "末地传送门带着方块实体");
    server.move_to_position(client, Vec3::new(0.5, -60.0, 0.3));
}

/// 玩家在末地，站在 `(10, 64, 10)` 那格末地传送门旁边，走开再走进门里（远过 10 格的移动
/// 直接放过去，不用等客户端确认传送）。
///
/// The player in the end walks off and back into the end portal at
/// `(10, 64, 10)` (moves over 10 blocks are applied directly, without
/// waiting for the client's teleport ack).
fn walk_into_end_portal(server: &mut Harness, client: &Client) {
    let region = region_of(server, client.id);
    for x in 8..=12 {
        for z in 8..=12 {
            put(region, BlockPos::new(x, 63, z), blocks::OBSIDIAN);
        }
    }
    put(region, BlockPos::new(10, 64, 10), blocks::END_PORTAL);
    server.move_to_position(client, Vec3::new(10.5, 64.0, 24.5));
    for _ in 0..4 {
        server.tick();
    }
    server.move_to_position(client, Vec3::new(10.5, 64.0, 10.4));
}

/// 用命令把玩家送进末地 `(10.5, 64, 10.5)`，脚下垫一块黑曜石。
fn go_to_the_end(server: &mut Harness, client: &Client) {
    load_in(server, DimId::End, ChunkPos::new(0, 0));
    put(
        region_holding(server, DimId::End, ChunkPos::new(0, 0)),
        BlockPos::new(10, 63, 24),
        blocks::OBSIDIAN,
    );
    run(
        server,
        client,
        "execute in minecraft:the_end run tp @s 10.5 64 24.5",
    );
    assert_eq!(dim_of_player(server, client.id), Some(DimId::End));
}

/// 玩家走进主世界的末地传送门：到末地的平台上（`END_SPAWN_POINT` 往下一格、朝西），平台
/// 5 × 5 的黑曜石、上面三层空气，挡路的石头没了；`end/root`、`story/enter_the_end` 完成。
/// 改坏确认：不补平台时石头还在、平台下面不是黑曜石。
///
/// A player walking into an overworld end portal lands on the end platform
/// (one below `END_SPAWN_POINT`, facing west) with 5 × 5 obsidian and three
/// layers of air, the stone in the way gone; `end/root` and
/// `story/enter_the_end` are done. Break-it: without the platform the stone
/// stays and there is no obsidian.
#[test]
fn a_player_walks_into_the_end_onto_the_platform() {
    fn enter(which: Option<TransitBreak>) -> (bool, Vec3, f32, bool) {
        with_break(which, || {
            let (mut server, client) = precise_world();
            load_in(&mut server, DimId::End, ChunkPos::new(6, 0));
            put(
                region_holding(&mut server, DimId::End, ChunkPos::new(6, 0)),
                BlockPos::new(101, 50, 1),
                blocks::STONE,
            );
            walk_into_overworld_portal(&mut server, &client);
            assert!(
                tick_until_in(&mut server, client.id, DimId::End, 20),
                "玩家到了末地"
            );
            let frames = client.take_frames();
            let positions = frames_with_id(&frames, clientbound::PLAYER_POSITION);
            let body = &positions.last().expect("末地平台落点").body;
            // Relative.DELTA 和 X_ROT，偏航绝对朝西。 / Relative.DELTA and X_ROT, absolute west yaw.
            assert_eq!(
                i32::from_be_bytes(body[body.len() - 4..].try_into().unwrap()),
                0x1f0
            );
            // 进度事件在下一刻玩家段末尾结算。 / Triggers settle at the next player phase.
            server.tick();
            let player = player_mut(&mut server, client.id);
            let (position, yaw) = (player.position(), player.yaw);
            let advancements =
                done(player, "minecraft:end/root") && done(player, "minecraft:story/enter_the_end");
            let region = region_holding(&mut server, DimId::End, ChunkPos::new(6, 0));
            let mut platform = true;
            for x in 98..=102 {
                for z in -2..=2 {
                    platform &=
                        region.chunks.block(BlockPos::new(x, 48, z)) == Some(blocks::OBSIDIAN);
                    for y in 49..=51 {
                        platform &=
                            region.chunks.block(BlockPos::new(x, y, z)) == Some(blocks::AIR);
                    }
                }
            }
            (platform, position, yaw, advancements)
        })
    }
    let (platform, position, yaw, advancements) = enter(None);
    assert!(platform, "平台是黑曜石加三层空气");
    assert_eq!(position, Vec3::new(100.5, 49.0, 0.5));
    assert_eq!(yaw, 90.0);
    assert!(advancements, "end/root 和 story/enter_the_end 完成");
    assert!(
        !enter(Some(TransitBreak::EndSkipsPlatform)).0,
        "不补平台没有被抓到"
    );
}

#[test]
fn falling_sand_lands_at_source_and_arrives_on_the_end_platform() {
    let (mut server, client) = precise_world();
    let pos = BlockPos::new(4, -60, 4);
    let region = region_of(&mut server, client.id);
    put(region, pos.above(), blocks::END_PORTAL);
    let mut sand = Entity::falling_block(pos.offset(0, 3, 0), BlockState(blocks::SAND));
    sand.delta.y = -3.0;
    let id = region.entities.spawn_row(sand.split());
    server.tick();
    let source = region_of(&mut server, client.id);
    assert_eq!(source.chunks.block(pos), Some(blocks::SAND));
    assert!(source.entities.public_at(id).is_none());
    for _ in 0..40 {
        for island in server.world.islands.iter() {
            if dim_of(island.id) == DimId::End
                && let Some(row) = island.region.entities.public_at(id)
            {
                assert_eq!(row.position, Vec3::new(100.5, 50.0, 0.5));
                assert!(
                    matches!(&row.kind, mc_bamboo_blocks::entity::KindPublic::FallingBlock { state, .. } if state.is(blocks::SAND))
                );
                return;
            }
        }
        server.tick();
    }
    panic!("下落方块没有到达末地");
}

/// 物品和猪走进主世界的末地传送门：下一刻离开主世界，落在 `END_SPAWN_POINT` 的底部中心
/// （不往下一格），猪朝西。改坏确认：按玩家的落点往下一格时落低了。
///
/// An item and a pig in an overworld end portal leave at once and land at
/// the bottom centre of `END_SPAWN_POINT` (not one lower), the pig facing
/// west. Break-it: the player's lower landing puts them one block down.
#[test]
fn an_item_and_a_pig_go_through_an_end_portal() {
    let landed = through(None);
    for (at, _) in landed {
        assert_eq!(
            at,
            Vec3::new(100.5, 50.0, 0.5),
            "落在 END_SPAWN_POINT 的底部中心"
        );
    }
    assert_eq!(landed[1].1, 90.0, "猪朝西");
    assert!(
        through(Some(TransitBreak::EndLandsEntitiesLow))
            .iter()
            .all(|(at, _)| at.y == 49.0),
        "实体落低一格没有被抓到"
    );
}

/// 物品和猪各走一趟，返回它们第一次出现在末地时的位置和朝向。
fn through(which: Option<TransitBreak>) -> [(Vec3, f32); 2] {
    with_break(which, through_inner)
}

fn through_inner() -> [(Vec3, f32); 2] {
    let (mut server, client) = precise_world();
    let (item, pig) = {
        let region = region_of(&mut server, client.id);
        put(region, BlockPos::new(4, -60, 4), blocks::END_PORTAL);
        put(region, BlockPos::new(6, -60, 4), blocks::END_PORTAL);
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let item = world.spawn_entity(Entity::ground_item(
            Vec3::new(4.5, -59.5, 4.5),
            ItemStack::new(items::STONE, 1),
        ));
        let pig = world.spawn_entity(Entity::by_mob_type(
            MobType::Pig,
            Vec3::new(6.5, -60.0, 4.5),
        ));
        (item, pig)
    };
    let mut landed = [None, None];
    for _ in 0..40 {
        server.tick();
        for (slot, uid) in [item, pig].into_iter().enumerate() {
            for island in server.world.islands.iter() {
                if landed[slot].is_none()
                    && dim_of(island.id) == DimId::End
                    && let Some(public) = island.region.entities.public_at(uid)
                {
                    let yaw = island
                        .region
                        .entities
                        .get(uid)
                        .map_or(f32::NAN, |entity| entity.y_rot);
                    landed[slot] = Some((public.position, yaw));
                }
            }
        }
        if landed.iter().all(Option::is_some) {
            break;
        }
    }
    [
        landed[0].expect("物品到了末地"),
        landed[1].expect("猪到了末地"),
    ]
}

/// 有重生点（`/spawnpoint`，强制）的玩家从末地回来落在重生点上（`pos + (0.5, 0.1, 0.5)`），
/// 没有过门音效。改坏确认：不看重生点时落在世界出生点。
///
/// A player with a (forced, `/spawnpoint`) respawn point returns onto it
/// (`pos + (0.5, 0.1, 0.5)`) without the portal sound. Break-it: ignoring
/// the point lands at the world spawn.
#[test]
fn leaving_the_end_goes_to_the_respawn_point() {
    fn back(which: Option<TransitBreak>) -> Vec3 {
        with_break(which, || {
            let (mut server, client) = precise_world();
            run(&mut server, &client, "spawnpoint @s 20 -60 20");
            player_mut(&mut server, client.id)
                .carried_save
                .set_seen_credits(true);
            go_to_the_end(&mut server, &client);
            client.take_frames();
            walk_into_end_portal(&mut server, &client);
            assert!(
                tick_until_in(&mut server, client.id, DimId::Overworld, 20),
                "回到主世界"
            );
            let frames = client.take_frames();
            assert!(
                frames_with_id(&frames, clientbound::LEVEL_EVENT).is_empty(),
                "出末地没有过门音效"
            );
            player_mut(&mut server, client.id).position()
        })
    }
    assert_eq!(back(None), Vec3::new(20.5, -59.9, 20.5));
    assert_ne!(
        back(Some(TransitBreak::EndReturnIgnoresSpawnPoint)),
        Vec3::new(20.5, -59.9, 20.5),
        "不看重生点没有被抓到"
    );
}

/// 第一次在末地进末地传送门：收到 `WIN_GAME`，人不在任何岛上，片尾表里有他，记下看过片尾；
/// 发 `PERFORM_RESPAWN` 以后在主世界重生（重生包保留属性修饰符），手里的东西还在，
/// 记 `CHANGED_DIMENSION(末地 → 主世界)`。第二次进门不放片尾，直接回主世界。
/// 改坏确认：当成看过时没有片尾；按死亡重生时东西没了。
///
/// The first end portal in the end: `WIN_GAME`, the player is on no island
/// but in the credits table, the credits are recorded as seen;
/// `PERFORM_RESPAWN` respawns them in the overworld (the respawn packet
/// keeps attribute modifiers) with their items and records
/// `CHANGED_DIMENSION(end → overworld)`. The second time there are no
/// credits and they go straight back. Break-it: treating the credits as seen
/// shows none; respawning as from death loses the items.
#[test]
fn the_first_return_from_the_end_shows_the_credits() {
    fn trip(which: Option<TransitBreak>) -> (bool, bool, bool) {
        with_break(which, || {
            let (mut server, client) = precise_world();
            {
                let player = player_mut(&mut server, client.id);
                let slot = player.inventory.hand_slot(mc_bamboo_core::Hand::Main);
                player.inventory.slots[slot] = ItemStack::new(items::DIAMOND, 3);
            }
            go_to_the_end(&mut server, &client);
            client.take_frames();
            walk_into_end_portal(&mut server, &client);
            let mut frames = Vec::new();
            for _ in 0..4 {
                server.tick();
                frames.extend(client.take_frames());
                if dim_of_player(&server, client.id).is_none() {
                    break;
                }
            }
            let credits = game_events(&frames).contains(&GameEvent::WIN_GAME);
            if !credits {
                return (false, false, false);
            }
            assert_eq!(dim_of_player(&server, client.id), None, "不在任何岛上");
            assert!(
                server.world.master.dim_transits.credits.contains(client.id),
                "在片尾表里"
            );
            // 片尾里乱发的包不算数。 / Stray packets during the credits are dropped.
            server.request(
                &client,
                PlayRequest::unsigned_command("gamemode adventure".to_owned()),
            );
            server.tick();
            server.request(
                &client,
                PlayRequest::ClientCommand {
                    action: ClientCommandKind::PerformRespawn,
                },
            );
            server.tick();
            let frames = client.take_frames();
            assert_eq!(
                dim_of_player(&server, client.id),
                Some(DimId::Overworld),
                "回到主世界"
            );
            let respawn = frames_with_id(&frames, clientbound::RESPAWN);
            assert_eq!(respawn.len(), 1, "一个重生包");
            assert_eq!(
                *respawn[0].body.last().expect("非空"),
                mc_bamboo_protocol::packet::play::respawn_keep::ATTRIBUTE_MODIFIERS
            );
            let player = player_mut(&mut server, client.id);
            assert!(player.carried_save.seen_credits(), "记下看过片尾");
            assert_ne!(
                player.game_mode,
                mc_bamboo_protocol::packet::play::GameMode::Adventure,
                "片尾里的命令没有执行"
            );
            let kept = player
                .inventory
                .slots
                .iter()
                .any(|stack| stack.item == items::DIAMOND && stack.count == 3);
            let changed = region_of(&mut server, client.id)
                .pending_triggers
                .iter()
                .any(|event| event.trigger == "minecraft:changed_dimension");
            // 第二次：没有片尾，直接回来。 / Second time: no credits.
            go_to_the_end(&mut server, &client);
            client.take_frames();
            walk_into_end_portal(&mut server, &client);
            let back = tick_until_in(&mut server, client.id, DimId::Overworld, 20);
            let frames = client.take_frames();
            assert!(back, "第二次直接回主世界");
            assert!(!game_events(&frames).contains(&GameEvent::WIN_GAME));
            (credits, kept, changed)
        })
    }
    assert_eq!(trip(None), (true, true, true));
    assert!(
        !trip(Some(TransitBreak::EndNoCredits)).0,
        "不放片尾没有被抓到"
    );
    assert!(
        !trip(Some(TransitBreak::CreditsDropData)).1,
        "按死亡重生没有被抓到"
    );
}

/// 片尾中下线：按「人在世界出生点」存（维度是主世界，位置是世界出生点那一格的底部中心），
/// 存档里记着看过片尾；再进服就在主世界。改坏确认：照他在末地的样子存时维度是末地。
///
/// Leaving during the credits saves the player as standing at the world
/// spawn (overworld, the bottom centre of the spawn block) with the credits
/// seen; rejoining lands in the overworld. Break-it: saving as they were in
/// the end keeps the end.
#[test]
fn leaving_during_the_credits_saves_at_the_world_spawn() {
    fn leave(which: Option<TransitBreak>) -> (String, [f64; 3], bool) {
        with_break(which, || {
            let root = std::env::temp_dir().join(format!(
                "bamboo-end-credits-leave-{}-{which:?}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            let mut server = Harness::new_islands_hybrid_with_save(2, &root, 0, 0, false);
            let client = server.join_and_settle("Kitten");
            player_mut(&mut server, client.id).permission_level = 4;
            go_to_the_end(&mut server, &client);
            walk_into_end_portal(&mut server, &client);
            for _ in 0..4 {
                server.tick();
            }
            assert_eq!(dim_of_player(&server, client.id), None, "在片尾里");
            // 人不在任何岛上，界面照样看得到他身上现在的东西。
            // On no island, and the panel still sees what they carry right now.
            let (send, answer) = std::sync::mpsc::channel();
            let ask = crate::management::panel::carried(client.uuid, move |carried| {
                send.send(carried.player.is_some()).unwrap();
            });
            server.world.accept_message(ask);
            server.tick();
            assert_eq!(answer.try_recv(), Ok(true));
            let spawn = server.world.master.global.state().spawn;
            server.leave(&client);
            server.tick();
            assert!(
                !server.world.master.dim_transits.credits.contains(client.id),
                "离开时从片尾表里拿掉"
            );
            server.shut_down();
            let dir = mc_bamboo_storage::world_dir::WorldDir::new(root.clone());
            let uuid = mc_bamboo_storage::world_dir::player_uuid_string(client.uuid.as_bytes());
            let bytes =
                mc_bamboo_storage::world_dir::read_player_bytes(&dir, &uuid).expect("存了玩家");
            let data =
                mc_bamboo_storage::player_data::PlayerData::from_gzip(&bytes).expect("读得回来");
            let _ = std::fs::remove_dir_all(&root);
            let at_spawn = [
                f64::from(spawn.pos.x) + 0.5,
                f64::from(spawn.pos.y),
                f64::from(spawn.pos.z) + 0.5,
            ];
            (
                data.dimension,
                data.position,
                data.seen_credits && data.position == at_spawn,
            )
        })
    }
    let (dimension, _, at_spawn) = leave(None);
    assert_eq!(dimension, "minecraft:overworld");
    assert!(at_spawn, "在世界出生点、看过片尾");
    assert_eq!(
        leave(Some(TransitBreak::CreditsSavedInTheEnd)).0,
        "minecraft:the_end",
        "照末地的样子存没有被抓到"
    );
}

/// 看过片尾的玩家在末地进门：回世界出生点（主世界），不发 `WIN_GAME`。物品在末地进门：落在
/// 世界出生点那一列的地面上。载着没看过片尾的玩家的猪不走（`Entity.canTeleport`），玩家看过
/// 片尾以后就走。改坏确认：不看 `canTeleport` 时猪带着人走了。
///
/// A player who has seen the credits goes back to the world spawn without
/// `WIN_GAME`. An item through the end portal lands on the ground of the
/// world spawn column. A pig carrying a player who has not seen the credits
/// stays (`Entity.canTeleport`) and goes once they have. Break-it: ignoring
/// `canTeleport` lets the pig leave.
#[test]
fn leaving_the_end_lands_at_the_world_spawn() {
    fn pig_trip(which: Option<TransitBreak>) -> bool {
        with_break(which, || {
            let (mut server, client) = precise_world();
            go_to_the_end(&mut server, &client);
            let region = region_of(&mut server, client.id);
            for x in 8..=12 {
                for z in 8..=12 {
                    put(region, BlockPos::new(x, 63, z), blocks::OBSIDIAN);
                }
            }
            put(region, BlockPos::new(10, 64, 10), blocks::END_PORTAL);
            let pig = {
                let (mut level, ticks) = region.block_level();
                let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
                world.spawn_entity(Entity::by_mob_type(
                    MobType::Pig,
                    Vec3::new(10.5, 64.0, 10.5),
                ))
            };
            crate::riding::mount(region, client.id, pig);
            for _ in 0..10 {
                server.tick();
            }
            server.world.islands.iter().any(|island| {
                dim_of(island.id) == DimId::End && island.region.entities.public_at(pig).is_some()
            })
        })
    }
    assert!(pig_trip(None), "载着没看过片尾的玩家的猪留在末地");
    assert!(
        !pig_trip(Some(TransitBreak::EndIgnoresCanTeleport)),
        "不看 canTeleport 没有被抓到"
    );

    // 物品先走（人留在末地，免得回去以后把它捡了）。
    // The item first (the player stays in the end so as not to pick it up).
    let (mut server, client) = precise_world();
    player_mut(&mut server, client.id)
        .carried_save
        .set_seen_credits(true);
    go_to_the_end(&mut server, &client);
    let item = {
        let region = region_of(&mut server, client.id);
        put(region, BlockPos::new(14, 63, 14), blocks::OBSIDIAN);
        put(region, BlockPos::new(14, 64, 14), blocks::END_PORTAL);
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.spawn_entity(Entity::ground_item(
            Vec3::new(14.5, 64.5, 14.5),
            ItemStack::new(items::STONE, 1),
        ))
    };
    let spawn = server.world.master.global.state().spawn;
    let mut item_at = None;
    for _ in 0..40 {
        server.tick();
        for island in server.world.islands.iter() {
            if dim_of(island.id) == DimId::Overworld
                && let Some(public) = island.region.entities.public_at(item)
            {
                item_at = Some(public.position);
            }
        }
        if item_at.is_some() {
            break;
        }
    }
    let item_at = item_at.expect("物品回到主世界");
    assert_eq!(
        (item_at.x, item_at.z),
        (f64::from(spawn.pos.x) + 0.5, f64::from(spawn.pos.z) + 0.5)
    );
    client.take_frames();
    walk_into_end_portal(&mut server, &client);
    assert!(
        tick_until_in(&mut server, client.id, DimId::Overworld, 20),
        "看过片尾直接回主世界"
    );
    assert!(!game_events(&client.take_frames()).contains(&GameEvent::WIN_GAME));
}

/// 片尾中的玩家照官方 `PlayerList` 照常接收全服广播：
/// - 玩家聊天（`PLAYER_CHAT`）与 `/say`（`DISGUISED_CHAT`）；
/// - 新玩家进服与离开的 Tab 名单增减（`PLAYER_INFO_UPDATE` / `PLAYER_INFO_REMOVE`）和
///   进出服系统消息（`SYSTEM_CHAT`）；
/// - 其他玩家切换游戏模式的 Tab 名单更新；
/// - 回来后不再补发重复的 Tab 名单包；
/// - 末地岛卸载后退回单岛（`!islands.several()`）时，片尾中的玩家仍照常收广播；
/// - `ChatVisibility::Hidden` 跳过聊天和系统消息，但仍收 Tab 名单更新。
///
/// 改坏确认：`CreditsDropBroadcasts` 下片尾中的玩家收不到任何广播。
///
/// Players in the credits keep receiving server-wide broadcasts as in vanilla
/// `PlayerList`: player chat, `/say`, tab list add/remove and join/leave
/// messages, game-mode tab updates, with no duplicate tab packets on return,
/// even after the end island unloads back to a single island. Hidden chat
/// skips chat/system messages while still receiving tab updates. Break-it:
/// `CreditsDropBroadcasts` drops all broadcasts to credits players.
#[test]
fn players_in_credits_receive_server_wide_broadcasts() {
    use mc_bamboo_protocol::packet::play::{ChatVisibility, ClientInformation, LastSeenUpdate};

    fn run(
        which: Option<TransitBreak>,
        hide_chat: bool,
        single_island: bool,
    ) -> (usize, usize, usize, usize, usize, usize) {
        with_break(which, || {
            let (mut server, alice) = precise_world();
            let bob = server.join_and_settle("Bob");
            player_mut(&mut server, bob.id).permission_level = 4;
            if hide_chat {
                let info = ClientInformation {
                    chat_visibility: ChatVisibility::Hidden,
                    ..ClientInformation::default()
                };
                server.request(&alice, PlayRequest::ClientInformation(info));
                server.tick();
            }
            if single_island {
                // 直接从唯一的主世界岛进片尾，覆盖 `!islands.several()` 的单岛快路径。
                // Enter credits directly from the sole overworld island to exercise
                // the `!islands.several()` single-island path.
                let from = server
                    .world
                    .islands
                    .island_of_player(alice.id)
                    .expect("Alice 在岛上");
                server.world.enter_credits(from, alice.id);
                assert!(!server.world.islands.several(), "单岛分支下应只有一个岛");
            } else {
                go_to_the_end(&mut server, &alice);
                walk_into_end_portal(&mut server, &alice);
                for _ in 0..8 {
                    server.tick();
                    if dim_of_player(&server, alice.id).is_none() {
                        break;
                    }
                }
            }
            assert!(
                server.world.master.dim_transits.credits.contains(alice.id),
                "Alice 在片尾表里"
            );
            alice.take_frames();
            bob.take_frames();

            // 1. Bob 发聊天消息（`PLAYER_CHAT`）。
            server.request(
                &bob,
                PlayRequest::Chat {
                    message: "hello credits".to_owned(),
                    signature: None,
                    time_millis: 1,
                    salt: 0,
                    last_seen: LastSeenUpdate {
                        offset: 0,
                        acknowledged: [0; 3],
                        checksum: 0,
                    },
                },
            );
            // 2. Bob 跑 `/say`（未签名的 `DISGUISED_CHAT`）。
            server.request(
                &bob,
                PlayRequest::unsigned_command("say hi from overworld".to_owned()),
            );
            server.tick();
            let frames = alice.take_frames();
            let player_chats = frames_with_id(&frames, clientbound::PLAYER_CHAT).len();
            let disguised_chats = frames_with_id(&frames, clientbound::DISGUISED_CHAT).len();

            // 3. Charlie 进服：Tab 名单新增 + 进服系统消息。
            let charlie = server.join("Charlie");
            server.tick();
            let frames = alice.take_frames();
            let tab_adds = frames_with_id(&frames, clientbound::PLAYER_INFO_UPDATE).len();
            let join_msgs = frames_with_id(&frames, clientbound::SYSTEM_CHAT).len();

            // 4. Bob 切换游戏模式：Tab 名单模式更新。
            server.request(
                &bob,
                PlayRequest::unsigned_command("gamemode adventure".to_owned()),
            );
            server.tick();
            let frames = alice.take_frames();
            let mode_updates = frames_with_id(&frames, clientbound::PLAYER_INFO_UPDATE).len();

            // 5. Charlie 离开：离开系统消息 + Tab 名单移除。
            server.leave(&charlie);
            server.tick();
            let frames = alice.take_frames();
            let tab_removes = frames_with_id(&frames, clientbound::PLAYER_INFO_REMOVE).len();
            let leave_msgs = frames_with_id(&frames, clientbound::SYSTEM_CHAT).len();

            // 6. Alice 结束片尾回到主世界：不应再补发重复的 Tab 名单增减包。
            server.request(
                &alice,
                PlayRequest::ClientCommand {
                    action: ClientCommandKind::PerformRespawn,
                },
            );
            server.tick();
            assert_eq!(dim_of_player(&server, alice.id), Some(DimId::Overworld));
            let return_frames = alice.take_frames();
            assert!(
                frames_with_id(&return_frames, clientbound::PLAYER_INFO_UPDATE).is_empty(),
                "片尾回来后不应重发 Tab 新增包"
            );
            assert!(
                frames_with_id(&return_frames, clientbound::PLAYER_INFO_REMOVE).is_empty(),
                "片尾回来后不应重发 Tab 移除包"
            );

            (
                player_chats,
                disguised_chats,
                tab_adds + mode_updates,
                tab_removes,
                join_msgs,
                leave_msgs,
            )
        })
    }

    // 正常（多岛）
    let (chats, disguised, tab_updates, tab_removes, joins, leaves) = run(None, false, false);
    assert_eq!(chats, 1, "片尾中应收到玩家聊天");
    assert_eq!(disguised, 1, "片尾中应收到 /say");
    assert!(tab_updates >= 2, "片尾中应收到进服与改模式的 Tab 更新");
    assert_eq!(tab_removes, 1, "片尾中应收到离开的 Tab 移除");
    assert_eq!(joins, 1, "片尾中应收到进服消息");
    assert_eq!(leaves, 1, "片尾中应收到离开消息");

    // 退回单岛快路径后同样有效
    let (chats, disguised, tab_updates, tab_removes, joins, leaves) = run(None, false, true);
    assert_eq!(chats, 1, "单岛路径下片尾中应收到玩家聊天");
    assert_eq!(disguised, 1, "单岛路径下片尾中应收到 /say");
    assert!(tab_updates >= 2, "单岛路径下片尾中应收到 Tab 更新");
    assert_eq!(tab_removes, 1, "单岛路径下片尾中应收到 Tab 移除");
    assert_eq!(joins, 1, "单岛路径下片尾中应收到进服消息");
    assert_eq!(leaves, 1, "单岛路径下片尾中应收到离开消息");

    // 聊天隐藏时跳过聊天与系统消息，但仍收 Tab 名单变化
    let (chats, disguised, tab_updates, tab_removes, joins, leaves) = run(None, true, false);
    assert_eq!(chats, 0, "HIDDEN 不收玩家聊天");
    assert_eq!(disguised, 0, "HIDDEN 不收 /say");
    assert!(tab_updates >= 2, "HIDDEN 仍收 Tab 更新");
    assert_eq!(tab_removes, 1, "HIDDEN 仍收 Tab 移除");
    assert_eq!(joins, 0, "HIDDEN 不收进服消息");
    assert_eq!(leaves, 0, "HIDDEN 不收离开消息");

    // 改坏确认：关掉片尾广播投递后全收不到
    assert_eq!(
        run(Some(TransitBreak::CreditsDropBroadcasts), false, false),
        (0, 0, 0, 0, 0, 0),
        "片尾丢广播没有被抓到"
    );
}
