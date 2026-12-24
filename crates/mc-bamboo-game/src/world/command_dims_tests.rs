//! 命令带维度（多维度设计稿第 10 节）的测试：主控上的命令看得到三个维度。
//!
//! - `/execute in` 在那个维度里写方块，反馈回到别的维度的来源；
//! - 选择器不限定世界时跨维度找，限定世界时只看来源的维度；
//! - `/tp` 到别的维度的实体；
//! - `/clone from … to …` 两头各在自己的维度；
//! - `/forceload` 记在来源的维度；`/time` 没写时钟时取来源维度的缺省时钟；
//! - 对别的维度的玩家改模式、给东西（按目标的维度取那一份 / 合池）。
//!
//! 每个测试都带改坏确认（[`DimBreak`]）。
//!
//! Tests for commands across dimensions (dimension design section 10): commands on the
//! master see all three dimensions. Each test has a break-it check.

use mc_bamboo_blocks::entity::{Entity, mob::MobType};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::{blocks, packets::play::clientbound};
use mc_bamboo_protocol::packet::play::{GameMode, PlayRequest};
use mc_bamboo_world::{director::TicketOp, ticket::TicketType};

use super::{
    dimensions::EMPTY_TIME_LIMIT,
    tests::{Client, Frame, Harness, frames_with_id},
};
use crate::{
    command::command_world::{DIM_BREAK, DimBreak},
    inbound::PlayerId,
    island::{IslandDrive, dim_of},
    player::Player,
    region::Region,
};

/// 开着一处改坏跑 `f`，跑完关掉。
fn with_break<T>(which: Option<DimBreak>, f: impl FnOnce() -> T) -> T {
    DIM_BREAK.with(|cell| cell.set(which));
    let out = f();
    DIM_BREAK.with(|cell| cell.set(None));
    out
}

/// 精确模式（齐步）的已加载世界，带一名收完区块、权限 4 的玩家；下界的区块 (0, 0) 已加载。
pub(crate) fn world_with_nether() -> (Harness, Client) {
    let mut server = Harness::new_loaded_with_drive(2, IslandDrive::Lockstep);
    let client = server.join_and_settle("Kitten");
    player_mut(&mut server, client.id).permission_level = 4;
    load_in(&mut server, DimId::Nether, ChunkPos::new(0, 0));
    (server, client)
}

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
pub(crate) fn region_holding(server: &mut Harness, dim: DimId, chunk: ChunkPos) -> &mut Region {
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
pub(crate) fn run(server: &mut Harness, client: &Client, command: &str) -> Vec<Frame> {
    client.take_frames();
    server.request(client, PlayRequest::unsigned_command(command.to_owned()));
    server.tick();
    client.take_frames()
}

/// 帧里有没有一条带着这个翻译键的系统消息。
fn has_message(frames: &[Frame], key: &str) -> bool {
    frames_with_id(frames, clientbound::SYSTEM_CHAT)
        .iter()
        .any(|frame| {
            frame
                .body
                .windows(key.len())
                .any(|window| window == key.as_bytes())
        })
}

/// 方块状态。
fn block_in(server: &mut Harness, dim: DimId, pos: BlockPos) -> Option<u32> {
    region_holding(server, dim, pos.chunk()).chunks.block(pos)
}

/// 在维度 `dim` 拿着区块的岛上放一只生物。
fn spawn_in(server: &mut Harness, dim: DimId, kind: MobType, at: Vec3) -> i32 {
    let region = region_holding(server, dim, BlockPos::containing(at).chunk());
    let (mut level, ticks) = region.block_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    world.spawn_entity(Entity::by_mob_type(kind, at))
}

/// 推进到玩家到了维度 `dim`。
fn wait_for_dim(server: &mut Harness, id: PlayerId, dim: DimId) {
    for _ in 0..64 {
        if dim_of_player(server, id) == dim {
            return;
        }
        server.tick();
    }
    panic!("玩家没能到 {dim}");
}

/// `/execute in minecraft:the_nether run setblock`：方块写进下界（不是主世界同一个坐标），
/// 成功反馈回到主世界的发起人那里。改坏确认：不换维度时写进了主世界；反馈不交给别的维度时
/// 发起人收不到。
///
/// `/execute in minecraft:the_nether run setblock` writes the nether (not the same
/// coordinates in the overworld) and the success feedback reaches the sender in the
/// overworld. Break-it: without switching the block lands in the overworld; without
/// routing the sender gets no feedback.
#[test]
fn execute_in_writes_the_other_dimension() {
    fn place(which: Option<DimBreak>) -> (bool, bool, bool) {
        with_break(which, || {
            let (mut server, client) = world_with_nether();
            let pos = BlockPos::new(3, 100, 3);
            let frames = run(
                &mut server,
                &client,
                "execute in minecraft:the_nether run setblock 3 100 3 minecraft:stone",
            );
            let nether = block_in(&mut server, DimId::Nether, pos) == Some(blocks::STONE);
            let overworld =
                region_of(&mut server, client.id).chunks.block(pos) == Some(blocks::STONE);
            (
                nether,
                overworld,
                has_message(&frames, "commands.setblock.success"),
            )
        })
    }
    assert_eq!(place(None), (true, false, true));
    assert_eq!(
        place(Some(DimBreak::NoSwitch)),
        (false, true, true),
        "不换维度没有被抓到"
    );
    assert_eq!(
        place(Some(DimBreak::NoFeedbackRoute)),
        (true, false, false),
        "反馈不交给别的维度没有被抓到"
    );
}

/// 选择器（官方 `EntitySelector.findEntities`）：不限定世界时遍历全部维度，下界的猪也选得到；
/// 带 `distance` 就只看来源的维度。改坏确认：只看当前维度时下界的猪选不到。
///
/// Selectors (official `EntitySelector.findEntities`): without a world limit every
/// dimension is searched and the nether pig is found; with `distance` only the source's
/// dimension is. Break-it: searching only the current dimension misses the nether pig.
#[test]
fn selectors_reach_every_dimension_unless_world_limited() {
    fn kill(which: Option<DimBreak>) -> (bool, bool) {
        with_break(which, || {
            let (mut server, client) = world_with_nether();
            let pig = spawn_in(
                &mut server,
                DimId::Nether,
                MobType::Pig,
                Vec3::new(8.5, 100.0, 8.5),
            );
            let alive = |server: &mut Harness| {
                region_holding(server, DimId::Nether, ChunkPos::new(0, 0))
                    .entities
                    .public_at(pig)
                    .is_some_and(|public| {
                        !public.removed
                            && matches!(&public.kind,
                                mc_bamboo_blocks::entity::KindPublic::Mob(mob) if mob.health > 0.0)
                    })
            };
            run(
                &mut server,
                &client,
                "kill @e[type=minecraft:pig,distance=..100000]",
            );
            let limited_spared = alive(&mut server);
            run(&mut server, &client, "kill @e[type=minecraft:pig]");
            (limited_spared, !alive(&mut server))
        })
    }
    assert_eq!(kill(None), (true, true));
    assert_eq!(
        kill(Some(DimBreak::SelectorHereOnly)),
        (true, false),
        "选择器只看当前维度没有被抓到"
    );
}

/// 下界空了很久、只有不让维度保持活动的票时不跑方块实体，这时传送过去也要进得去。
/// 改坏确认：合岛要求两边方块实体表的时钟相同时，调试构建在这里停掉整个服务器。
///
/// A nether empty for long, held only by a ticket that does not keep it active, runs no block
/// entities; a teleport must still land. Break-it: requiring both block entity clocks to agree
/// on a merge stops the whole server here in debug builds.
#[test]
fn tp_lands_in_a_nether_that_stood_empty() {
    let mut server = Harness::new_loaded_with_drive(2, IslandDrive::Lockstep);
    let client = server.join_and_settle("Kitten");
    player_mut(&mut server, client.id).permission_level = 4;
    server.world.apply_ticket_ops_in(
        DimId::Nether,
        [TicketOp::Add {
            ty: TicketType::Dragon,
            pos: ChunkPos::new(0, 0),
            level: 31,
        }],
    );
    for _ in 0..64 {
        server.tick();
    }
    server.world.master.global.empty_time[DimId::Nether] = EMPTY_TIME_LIMIT;
    for _ in 0..3 {
        server.tick();
    }
    let _ = run(
        &mut server,
        &client,
        "execute in minecraft:the_nether run tp Kitten 8.5 100 8.5",
    );
    wait_for_dim(&mut server, client.id, DimId::Nether);
}

/// `/tp @s <下界的实体>`（官方 `teleportToEntity` 送到目的实体所在的维度）：玩家到了下界，
/// 落在猪的位置。改坏确认：不按目标的维度换的时候玩家留在主世界。
///
/// `/tp @s <an entity in the nether>` (official `teleportToEntity` sends to the
/// destination's dimension): the player reaches the nether at the pig. Break-it: without
/// switching to the destination's dimension the player stays in the overworld.
#[test]
fn tp_reaches_an_entity_in_another_dimension() {
    fn teleport(which: Option<DimBreak>) -> DimId {
        with_break(which, || {
            let (mut server, client) = world_with_nether();
            spawn_in(
                &mut server,
                DimId::Nether,
                MobType::Pig,
                Vec3::new(8.5, 100.0, 8.5),
            );
            run(&mut server, &client, "tp @s @e[type=minecraft:pig,limit=1]");
            for _ in 0..16 {
                server.tick();
            }
            dim_of_player(&server, client.id)
        })
    }
    assert_eq!(teleport(None), DimId::Nether);
    assert_eq!(
        teleport(Some(DimBreak::NoSwitch)),
        DimId::Overworld,
        "不按目的实体的维度传送没有被抓到"
    );
}

/// `/clone from minecraft:the_nether … to minecraft:overworld …`：源在下界、目标在主世界。
/// 改坏确认：不管 `from` / `to` 时从主世界抄，目标不是石头。
///
/// `/clone from minecraft:the_nether … to minecraft:overworld …` reads the nether and
/// writes the overworld. Break-it: ignoring `from` / `to` copies the overworld and the
/// destination is not stone.
#[test]
fn clone_copies_between_dimensions() {
    fn copy(which: Option<DimBreak>) -> bool {
        with_break(which, || {
            let (mut server, client) = world_with_nether();
            run(
                &mut server,
                &client,
                "execute in minecraft:the_nether run setblock 2 100 2 minecraft:stone",
            );
            run(
                &mut server,
                &client,
                "clone from minecraft:the_nether 2 100 2 2 100 2 to minecraft:overworld 3 -50 3",
            );
            region_of(&mut server, client.id)
                .chunks
                .block(BlockPos::new(3, -50, 3))
                == Some(blocks::STONE)
        })
    }
    assert!(copy(None));
    assert!(!copy(Some(DimBreak::CloneSameDim)), "不管维度没有被抓到");
}

/// `/forceload` 和 `/time` 按来源的维度：`execute in minecraft:the_nether run forceload add`
/// 记在下界；下界没有缺省时钟，`/time query time` 报 `no_default_clock`。改坏确认：强制加载
/// 记进主世界；时钟一律用主世界的时候不报错。
///
/// `/forceload` and `/time` follow the source's dimension: the force-load lands in the
/// nether, and the nether has no default clock so `/time query time` fails with
/// `no_default_clock`. Break-it: recording in the overworld; using the overworld clock
/// regardless does not fail.
#[test]
fn forceload_and_time_follow_the_source_dimension() {
    fn follow(which: Option<DimBreak>) -> (bool, bool, bool) {
        with_break(which, || {
            let (mut server, client) = world_with_nether();
            run(
                &mut server,
                &client,
                "execute in minecraft:the_nether run forceload add 200 200",
            );
            let chunk = ChunkPos::new(12, 12);
            let global = &server.world.master.global;
            let nether = global.forced_in(DimId::Nether).contains(&chunk);
            let overworld = global.forced_in(DimId::Overworld).contains(&chunk);
            let frames = run(
                &mut server,
                &client,
                "execute in minecraft:the_nether run time query time",
            );
            (
                nether,
                overworld,
                has_message(&frames, "commands.time.no_default_clock"),
            )
        })
    }
    assert_eq!(follow(None), (true, false, true));
    assert_eq!(
        follow(Some(DimBreak::ForceloadOverworld)),
        (false, true, true),
        "强制加载记错维度没有被抓到"
    );
    assert_eq!(
        follow(Some(DimBreak::TimeOverworldClock)),
        (true, false, false),
        "缺省时钟不按维度没有被抓到"
    );
}

/// 别的维度的玩家：主世界的 OP 给下界的玩家改模式（按目标所在的维度取那一份），
/// `execute as @a run give @s` 给两名玩家各一颗钻石（`/give` 要玩家所在的世界，按目标的
/// 维度取那一份），`execute as @a run xp add @s 1 levels` 给两名玩家各一级（只碰玩家的命令
/// 合池）。改坏确认：不按目标的维度取时下界的玩家模式没变；不合池时下界的玩家没长等级。
///
/// A player in another dimension: an op in the overworld changes the nether player's
/// game mode (the target's own share), `execute as @a run give @s` gives both players a
/// diamond (`/give` needs the player's own level, so it takes the target's share), and
/// `execute as @a run xp add @s 1 levels` gives both a level (player-only commands run
/// pooled). Break-it: without routing the nether player's mode stays; without pooling the
/// nether player gains no level.
#[test]
fn players_in_other_dimensions_are_reached() {
    fn reach(which: Option<DimBreak>) -> (bool, usize, usize) {
        let (mut server, client) = world_with_nether();
        let other = server.join_and_settle("Other");
        run(
            &mut server,
            &client,
            "execute in minecraft:the_nether run tp Other 8.5 100 8.5",
        );
        wait_for_dim(&mut server, other.id, DimId::Nether);
        with_break(which, || {
            run(&mut server, &client, "gamemode adventure Other");
            run(
                &mut server,
                &client,
                "execute as @a run give @s minecraft:diamond",
            );
            run(&mut server, &client, "execute as @a run xp add @s 1 levels");
        });
        let adventure = player_mut(&mut server, other.id).game_mode == GameMode::Adventure;
        let diamonds = [client.id, other.id]
            .into_iter()
            .filter(|&id| {
                player_mut(&mut server, id)
                    .inventory
                    .slots
                    .iter()
                    .any(|stack| stack.item == mc_bamboo_data::items::DIAMOND)
            })
            .count();
        let levelled = [client.id, other.id]
            .into_iter()
            .filter(|&id| player_mut(&mut server, id).experience.level > 0)
            .count();
        (adventure, diamonds, levelled)
    }
    assert_eq!(reach(None), (true, 2, 2));
    assert!(
        !reach(Some(DimBreak::NoRoute)).0,
        "不按目标的维度取那一份没有被抓到"
    );
    assert_eq!(
        reach(Some(DimBreak::NoPool)).2,
        1,
        "只碰玩家的命令不合池没有被抓到"
    );
}

/// `/give` 给下界的玩家（只碰玩家的命令，合池执行，下界那一份没借进来）：放得下时的捡起声只有
/// 同一维度的人听得到，站在主世界同一坐标上的发起人听不到；背包满时多出的那份记在玩家身上，
/// 回到下界的岛后掉在他脚下，不落进主世界同一个坐标，也不丢。改坏确认（手动改坏，记在交接
/// 记录）：不记在玩家身上时 70 个石头没了；不按维度筛听众时发起人也收到捡起声。
///
/// `/give` to a nether player (a player-only command, run pooled without the nether share):
/// when the stack fits, only players of the same dimension hear the pickup sound, so the
/// sender standing at the same coordinates in the overworld does not; with a full inventory
/// the overflow is kept on the player and drops at their feet back on the nether island,
/// neither in the overworld at the same coordinates nor lost. Break-it (by hand, noted in the
/// handoff notes): without keeping it on the player the 70 stone are gone; without the
/// dimension filter the sender hears the sound too.
#[test]
fn give_drops_and_sounds_stay_in_the_target_dimension() {
    fn varint(mut value: u32) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }
    let pickup = varint(
        u32::from(mc_bamboo_data::sounds::sound_event(
            "minecraft:entity.item.pickup",
        )) + 1,
    );
    let hears = |frames: &[Frame]| {
        frames_with_id(frames, clientbound::SOUND)
            .iter()
            .any(|frame| frame.body.starts_with(&pickup))
    };
    let (mut server, client) = world_with_nether();
    let other = server.join_and_settle("Other");
    run(
        &mut server,
        &client,
        "execute in minecraft:the_nether run tp Other 8.5 100 8.5",
    );
    wait_for_dim(&mut server, other.id, DimId::Nether);
    // 发起人站到主世界里同一个坐标，同一刻再给。
    // The sender steps onto the same coordinates in the overworld; the give follows in the
    // same tick.
    let give = |server: &mut Harness, count: i32| {
        let at = player_mut(server, other.id).position();
        client.take_frames();
        other.take_frames();
        server.request(
            &client,
            PlayRequest::unsigned_command(format!("tp Kitten {} {} {}", at.x, at.y, at.z)),
        );
        server.request(
            &client,
            PlayRequest::unsigned_command(format!("give Other minecraft:stone {count}")),
        );
        server.tick();
        assert_eq!(dim_of_player(server, client.id), DimId::Overworld);
        (client.take_frames(), other.take_frames())
    };
    let (sender, receiver) = give(&mut server, 1);
    assert!(hears(&receiver), "被给的人要听到捡起声");
    assert!(!hears(&sender), "别的维度的人不该听到捡起声");

    {
        // 生存模式：创造模式放不下的那份 `Inventory.add` 直接清掉。
        // Survival: in creative `Inventory.add` simply clears what does not fit.
        let player = player_mut(&mut server, other.id);
        player.game_mode = GameMode::Survival;
        for slot in 0..36 {
            player.inventory.slots[crate::inventory::menu_slot(slot)] =
                mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::DIRT, 64);
        }
    }
    let uuid = *player_mut(&mut server, other.id).uuid.as_bytes();
    give(&mut server, 70);
    server.tick();
    server.tick();
    let dropped = |server: &mut Harness, dim: DimId| -> i32 {
        let region = region_holding(server, dim, ChunkPos::new(0, 0));
        region
            .entities
            .ids()
            .into_iter()
            .filter_map(|uid| region.entities.get(uid))
            .filter_map(|entity| match &entity.kind {
                mc_bamboo_blocks::entity::EntityKind::Item(item)
                    if item.target == Some(uuid) && item.pickup_delay == 0 =>
                {
                    Some(item.stack.count)
                }
                _ => None,
            })
            .sum()
    };
    assert_eq!(dropped(&mut server, DimId::Nether), 70);
    assert_eq!(dropped(&mut server, DimId::Overworld), 0);
}
