//! 只给人看的方块、按坐标放的粒子和声音、地图和群系，都看玩家真收到了什么。
//! Blocks only one player sees, particles and sounds at a position, maps and biomes, all judged by
//! what players receive.
use mc_bamboo_data::{blocks, packets::play::clientbound};
use mc_bamboo_plugin::{
    BlocksContext, MapRect,
    abi::{self, Status},
};
use mc_bamboo_protocol::packet::play::PlayRequest;

use super::super::tests::{Client, Frame, Harness, block_changes, frames_with_id};
use crate::plugin::{self, Call, handle};
use mc_bamboo_core::BlockPos;

fn start(islands: bool) -> (Harness, Client) {
    let mut h = if islands {
        Harness::new_islands(2, 2)
    } else {
        Harness::new_loaded(2)
    };
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
    }
    h.world.install_plugins(mc_bamboo_plugin::noop(), false);
    let client = h.join_and_settle("Viewer");
    h.receive_all_chunks(&client);
    client.take_frames();
    (h, client)
}

fn join_far(h: &mut Harness) -> Client {
    let far = h.join_and_settle("Far");
    h.move_to(&far, 808.5, 8.5);
    h.receive_all_chunks(&far);
    far
}

fn act<T>(h: &mut Harness, near: &Client, work: impl FnOnce(&mut Call<'_, '_>) -> T) -> T {
    plugin::scoped(h.player_region(near), |_, call, _| work(call)).unwrap()
}

fn write(pos: BlockPos, state: Option<u32>) -> abi::BlockWrite {
    abi::BlockWrite {
        pos: abi::BlockPos {
            x: pos.x,
            y: pos.y,
            z: pos.z,
        },
        state: state.map_or(abi::BLOCK_UNCHANGED, u64::from),
        ..Default::default()
    }
}

/// 他最后以为这一格是什么。 / What the client last took this cell to be.
fn seen(frames: &[Frame], pos: BlockPos) -> Option<u32> {
    block_changes(frames)
        .into_iter()
        .rfind(|&(at, _)| at == pos)
        .map(|(_, state)| state)
}

#[test]
fn false_blocks_survive_updates_and_resends_until_restored() {
    let (mut h, client) = start(false);
    let me = handle(client.id);
    let feet = h.player(&client).position();
    let pos = BlockPos::new(feet.x as i32 + 3, -60, feet.z as i32);
    let show = |h: &mut Harness, state| {
        act(h, &client, |call| {
            call.show_blocks(0, me, 0, &[write(pos, state)])
        })
    };
    assert_eq!(show(&mut h, Some(blocks::GOLD_BLOCK)), Ok(()));
    h.tick();
    assert_eq!(seen(&client.take_frames(), pos), Some(blocks::GOLD_BLOCK));
    // 世界没有变。 / The world did not change.
    assert_eq!(h.world_region().chunks.block(pos), Some(blocks::AIR));

    // 真方块变了，他看到的还是假的；旁边的照常。 / A real change is covered again; its neighbour is not.
    let beside = pos.offset(0, 1, 0);
    let real = [
        write(pos, Some(blocks::STONE)),
        write(beside, Some(blocks::STONE)),
    ];
    let written = act(&mut h, &client, |call| {
        call.write_blocks(0, &real, abi::EDIT_ALL)
    });
    assert_eq!(written, Ok(2));
    h.tick();
    let frames = client.take_frames();
    assert_eq!(seen(&frames, pos), Some(blocks::GOLD_BLOCK));
    assert_eq!(seen(&frames, beside), Some(blocks::STONE));

    // 点一下就露出真的。 / A click brings out the real block.
    let click = PlayRequest::UseItemOn {
        hand: mc_bamboo_core::Hand::Main,
        pos,
        face: mc_bamboo_core::Direction::West,
        cursor: (0.0, 0.5, 0.5),
        inside: false,
        world_border_hit: false,
        sequence: 1,
    };
    h.request(&client, click);
    h.tick();
    assert_eq!(seen(&client.take_frames(), pos), Some(blocks::STONE));
    assert!(h.player(&client).ghosts.is_none());
    assert_eq!(show(&mut h, Some(blocks::GOLD_BLOCK)), Ok(()));
    h.tick();

    // 走开再回来，区块重发，后面跟着假方块。 / The chunk is sent again with the false block after it.
    h.move_to(&client, feet.x + 200.0, feet.z);
    h.receive_all_chunks(&client);
    h.move_to(&client, feet.x, feet.z);
    client.take_frames();
    let mut frames = Vec::new();
    for _ in 0..200 {
        h.tick();
        let new = client.take_frames();
        for _ in frames_with_id(&new, clientbound::CHUNK_BATCH_FINISHED) {
            h.acknowledge_batch(&client, 64.0);
        }
        frames.extend(new);
        if seen(&frames, pos).is_some() {
            break;
        }
    }
    assert_eq!(seen(&frames, pos), Some(blocks::GOLD_BLOCK));

    // 别的插件撤不掉，自己撤掉以后看到真的。 / Another plugin cannot restore it; the owner can.
    let other = act(&mut h, &client, |call| {
        call.show_blocks(1, me, 0, &[write(pos, None)])
    });
    assert_eq!(other, Ok(()));
    h.tick();
    assert_eq!(seen(&client.take_frames(), pos), None);
    assert_eq!(show(&mut h, None), Ok(()));
    h.tick();
    assert_eq!(seen(&client.take_frames(), pos), Some(blocks::STONE));
    assert!(h.player(&client).ghosts.is_none());

    // 插件停用以后也露出真的。 / Disabling the plugin shows the real block as well.
    assert_eq!(show(&mut h, Some(blocks::GOLD_BLOCK)), Ok(()));
    h.tick();
    client.take_frames();
    let session = h.world.plugins.clone().unwrap();
    let task = session.blocks.reclaim(vec![0]).unwrap();
    h.world.route_plugin_delivery(task);
    h.tick();
    assert_eq!(seen(&client.take_frames(), pos), Some(blocks::STONE));
    assert!(h.player(&client).ghosts.is_none());
}

/// 挖假方块时先露出真的；去过别的维度再回来，假方块不会又冒出来。
/// Digging at a false block shows the real one first, and a trip to another dimension forgets them.
#[test]
fn digging_reveals_and_changing_dimension_forgets() {
    use mc_bamboo_protocol::packet::play::PlayerActionKind;
    for creative in [false, true] {
        let (mut h, client) = start(false);
        let me = handle(client.id);
        let feet = h.player(&client).position();
        let pos = BlockPos::new(feet.x as i32 + 2, -61, feet.z as i32);
        let real = h.world_region().chunks.block(pos).unwrap();
        if !creative {
            let player = h
                .player_region(&client)
                .players
                .get_mut(&client.id)
                .unwrap();
            player.game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
        }
        let show = |h: &mut Harness, dim| {
            act(h, &client, |call| {
                call.show_blocks(0, me, dim, &[write(pos, Some(blocks::GOLD_BLOCK))])
            })
        };
        assert_eq!(show(&mut h, 0), Ok(()));
        h.tick();
        client.take_frames();
        h.request(
            &client,
            PlayRequest::PlayerAction {
                action: PlayerActionKind::StartDestroyBlock,
                pos,
                face: mc_bamboo_core::Direction::Up,
                sequence: 1,
            },
        );
        h.tick();
        let now = h.world_region().chunks.block(pos).unwrap();
        assert_eq!(now != real, creative, "only creative breaks it at once");
        assert_eq!(seen(&client.take_frames(), pos), Some(now), "{creative}");
        assert!(h.player(&client).ghosts.is_none());

        assert_eq!(show(&mut h, 0), Ok(()));
        assert!(h.player(&client).ghosts.is_some());
        crate::dimension_change::depart(h.player_region(&client), client.id);
        assert!(h.player(&client).ghosts.is_none());
    }
}

#[test]
fn false_blocks_reach_other_islands_and_only_people_online() {
    let (mut h, near) = start(true);
    let far = join_far(&mut h);
    let me = handle(far.id);
    let feet = h.player(&far).position();
    let pos = BlockPos::new(feet.x as i32 + 2, -60, feet.z as i32);
    let cells = [write(pos, Some(blocks::GOLD_BLOCK))];
    far.take_frames();
    let sent = act(&mut h, &near, |call| call.show_blocks(0, me, 0, &cells));
    assert_eq!(sent, Ok(()));
    let mut frames = Vec::new();
    for _ in 0..4 {
        h.tick();
        frames.extend(far.take_frames());
    }
    assert_eq!(seen(&frames, pos), Some(blocks::GOLD_BLOCK));
    let gone = act(&mut h, &near, |call| call.show_blocks(0, 9999, 0, &cells));
    assert_eq!(gone, Err(Status::GONE));
    let zero = act(&mut h, &near, |call| call.show_blocks(0, 0, 0, &cells));
    assert_eq!(zero, Err(Status::INVALID));
}

#[test]
fn particles_and_sounds_reach_who_they_should() {
    let (mut h, near) = start(true);
    let far = join_far(&mut h);
    let at = |h: &Harness, client: &Client| h.player(client).position();
    let (here, there) = (at(&h, &near), at(&h, &far));
    let point = |p: mc_bamboo_core::Vec3, dx: f64| abi::ParticlePoint {
        x: p.x + dx,
        y: p.y,
        z: p.z,
        count: 1,
        ..Default::default()
    };
    let points = [point(here, 1.0), point(here, 25.0), point(here, 60.0)];
    let mut run = |work: &mut dyn FnMut(&mut Call<'_, '_>) -> Result<(), Status>| {
        for client in [&near, &far] {
            client.take_frames();
        }
        let result = act(&mut h, &near, |call| work(call));
        for _ in 0..4 {
            h.tick();
        }
        let count = |client: &Client| {
            let frames = client.take_frames();
            (
                frames_with_id(&frames, clientbound::LEVEL_PARTICLES).len(),
                frames_with_id(&frames, clientbound::SOUND).len(),
            )
        };
        (result, count(&near), count(&far))
    };
    let flame = "minecraft:flame";
    // 远处那个点在 32 格以外。 / The last point is more than 32 blocks away.
    let near_only = run(&mut |c| c.particles_at(0, flame, &points[..2], None, false));
    assert_eq!(near_only, (Ok(()), (2, 0), (0, 0)));
    let spread = run(&mut |c| c.particles_at(0, flame, &points, None, false));
    assert_eq!(spread, (Ok(()), (2, 0), (0, 0)));
    let forced = run(&mut |c| c.particles_at(0, flame, &points, None, true));
    assert_eq!(forced, (Ok(()), (3, 0), (0, 0)));
    // 点名的不看远近，在别的岛也收得到。 / Named viewers get it at any distance on any island.
    let both = [handle(near.id), handle(far.id), 9999];
    let named = run(&mut |c| c.particles_at(0, flame, &points[..1], Some(&both), false));
    assert_eq!(named, (Ok(()), (1, 0), (1, 0)));
    let elsewhere = run(&mut |c| c.particles_at(1, flame, &points[..1], Some(&both), false));
    assert_eq!(elsewhere, (Ok(()), (0, 0), (0, 0)));
    let nonsense = run(&mut |c| c.particles_at(0, "minecraft:nope", &points[..1], None, false));
    assert_eq!(nonsense.0, Err(Status::INVALID));
    let trailing = run(&mut |c| c.particles_at(0, "minecraft:flame x", &points[..1], None, false));
    assert_eq!(trailing.0, Err(Status::INVALID));

    let place = |p: mc_bamboo_core::Vec3| abi::Location {
        dimension: 0,
        x: p.x,
        y: p.y,
        z: p.z,
    };
    let sound = run(&mut |c| c.sound_at(place(here), "ui.button.click", 0, 1., 1., None));
    assert_eq!(sound, (Ok(()), (0, 1), (0, 0)));
    // 不在手里的地方转给那座岛。 / A place on another island is passed on to it.
    let remote = run(&mut |c| c.sound_at(place(there), "pack:custom", 10, 1., 1., None));
    assert_eq!(remote, (Ok(()), (0, 0), (0, 1)));
    let nowhere = abi::Location {
        dimension: 9,
        ..place(here)
    };
    let nowhere = run(&mut |c| c.sound_at(nowhere, "pack:custom", 0, 1., 1., None));
    assert_eq!(nowhere.0, Err(Status::NOT_OWNED));
}

#[test]
fn maps_are_painted_for_holders_and_sent_to_one_player() {
    let (mut h, client) = start(false);
    let me = handle(client.id);
    let first = act(&mut h, &client, |c| c.create_map()).unwrap();
    let map = act(&mut h, &client, |c| c.create_map()).unwrap();
    assert_eq!(map, first + 1);
    let rect = |x, y, width, height| MapRect {
        x,
        y,
        width,
        height,
    };
    // 新建的当刻就能画。 / It can be painted in the tick that created it.
    let painted = act(&mut h, &client, |c| {
        c.paint_map(map, rect(0, 0, 2, 2), &[4, 5, 6, 7])?;
        c.paint_map(map, rect(10, 20, 1, 1), &[9])
    });
    assert_eq!(painted, Ok(()));
    let missing = act(&mut h, &client, |c| {
        c.paint_map(map + 1, rect(0, 0, 1, 1), &[1])
    });
    assert_eq!(missing, Err(Status::NOT_FOUND));
    h.tick();
    let stored = h.global().maps().get(map).unwrap();
    assert!(stored.locked);
    assert_eq!(
        [0, 1, 128, 129, 20 * 128 + 10].map(|at| stored.colors[at]),
        [4, 5, 6, 7, 9]
    );
    let item = crate::map::make_filled_map(map);
    let slot = crate::inventory::menu_slot(0);
    let player = h
        .player_region(&client)
        .players
        .get_mut(&client.id)
        .unwrap();
    player.inventory.slots[slot] = item;
    for _ in 0..20 {
        h.tick();
    }
    let patches = |frames: &[Frame]| -> usize {
        frames_with_id(frames, clientbound::MAP_ITEM_DATA)
            .iter()
            .filter(|frame| frame.body.last() != Some(&0) || frame.body.len() > 8)
            .count()
    };
    assert!(patches(&client.take_frames()) > 0);
    // 两次画在一刻里合成一个包。 / Two paints in one tick reach the holder as one packet.
    act(&mut h, &client, |c| {
        c.paint_map(map, rect(0, 0, 1, 1), &[40])?;
        c.paint_map(map, rect(3, 3, 1, 1), &[41])
    })
    .unwrap();
    for _ in 0..20 {
        h.tick();
    }
    let frames = client.take_frames();
    let updates = frames_with_id(&frames, clientbound::MAP_ITEM_DATA);
    let with_colors: Vec<_> = updates.iter().filter(|f| f.body.len() > 16).collect();
    assert_eq!(with_colors.len(), 1);

    let sent = act(&mut h, &client, |c| {
        c.send_map(me, map, rect(0, 0, 1, 1), &[33])
    });
    assert_eq!(sent, Ok(()));
    let absent = act(&mut h, &client, |c| {
        c.send_map(9999, map, rect(0, 0, 1, 1), &[33])
    });
    assert_eq!(absent, Err(Status::GONE));
    h.tick();
    assert_eq!(patches(&client.take_frames()), 1);
    assert_eq!(h.global().maps().get(map).unwrap().colors[0], 40);
}

#[test]
fn biomes_change_on_the_grid_and_go_out_once() {
    let (mut h, client) = start(false);
    let desert = mc_bamboo_data::registries::biome::DESERT as u32;
    let area = |min: [i32; 3], max: [i32; 3]| abi::Area {
        dimension: 0,
        min: abi::BlockPos {
            x: min[0],
            y: min[1],
            z: min[2],
        },
        max: abi::BlockPos {
            x: max[0],
            y: max[1],
            z: max[2],
        },
    };
    let changed = act(&mut h, &client, |c| {
        let first = c.set_biome(area([1, -60, 1], [6, -59, 2]), desert)?;
        Ok::<_, Status>((first, c.set_biome(area([0, -60, 0], [8, -56, 8]), desert)?))
    });
    assert_eq!(changed, Ok((2, 2)));
    let biome = |h: &Harness, x| h.world_region().chunks.biome_at(BlockPos::new(x, -58, 3));
    assert_eq!((biome(&h, 0), biome(&h, 7)), (Some(desert), Some(desert)));
    assert_ne!(biome(&h, 8), Some(desert));
    h.tick();
    let frames = client.take_frames();
    assert_eq!(frames_with_id(&frames, clientbound::CHUNKS_BIOMES).len(), 1);
    let bad = act(&mut h, &client, |c| {
        c.set_biome(area([0, 0, 0], [1, 1, 1]), 60_000)
    });
    assert_eq!(bad, Err(Status::INVALID));
    let far = act(&mut h, &client, |c| {
        c.set_biome(area([90_000, 0, 0], [90_001, 1, 1]), desert)
    });
    assert_eq!(far, Err(Status::NOT_OWNED));
}
