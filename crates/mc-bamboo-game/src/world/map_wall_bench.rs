//! 地图画墙的固定负载：一面墙上挂满装着地图的展示框，旁边站着一群人，量每刻的指令数、
//! 世界线程 CPU 时间、分配次数和字节，并给每名玩家收到的每个地图包连同它是哪一刻到的算一个
//! 校验值，两个版本的校验值相同就是内容、时刻和次序都没变。
//!
//! 环境变量：`BENCH_FRAMES`（缺省 500）、`BENCH_PLAYERS`（缺省 20）、`BENCH_TICKS`（缺省 200）、
//! `BENCH_ALIGNED=1`（所有展示框同一刻广播；缺省平均错开在 10 刻里）、`BENCH_CARRY`（几个人
//! 手里拿着墙上的图来回走，缺省 0）、`BENCH_QUEUED=0`（岛当场改全服状态；缺省和正式服务端一样
//! 攒到交回时由主控做）。
//!
//! `cargo test -p mc-bamboo-game --release --lib map_wall_load -- --ignored --nocapture --test-threads 1`
//!
//! A wall of framed maps with a crowd beside it: instructions, thread CPU
//! time, allocations and bytes per tick, and a checksum over every map packet
//! of every player together with the tick it arrived on.

use std::time::Instant;

use mc_bamboo_blocks::entity::{Entity, EntityKind};
use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::{blocks, packets::play::clientbound};
use mc_bamboo_protocol::item::ItemStack;

use super::{
    entity_phase_bench::{number_from_env, process_counters, quantile_ms},
    tests::{Client, Harness, SPAWN_Y, client_requesting},
};
use crate::{
    alloc_count,
    global_port::PortMode,
    map::{MapItemSavedData, make_filled_map},
};

const VIEW: i32 = 5;
const FLOOR: i32 = SPAWN_Y as i32;
/// 墙宽。2000 个展示框是 50 × 40。
const WIDTH: usize = 50;
const WALL_Z: i32 = -12;

struct Checksum(u64);

impl Checksum {
    fn mix(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
        }
    }
}

/// 收下这一刻的包：地图包算进校验值，区块批次回确认。返回地图包的个数和字节。
fn receive(
    server: &Harness,
    clients: &[Client],
    tick: u64,
    sum: &mut Checksum,
) -> (usize, usize, usize) {
    let (mut packets, mut bytes, mut batches) = (0, 0, 0);
    for (index, client) in clients.iter().enumerate() {
        for frame in client.take_frames() {
            if frame.id == clientbound::MAP_ITEM_DATA {
                sum.mix(&tick.to_le_bytes());
                sum.mix(&(index as u64).to_le_bytes());
                sum.mix(&frame.body);
                packets += 1;
                bytes += frame.body.len();
            } else if frame.id == clientbound::CHUNK_BATCH_FINISHED {
                server.acknowledge_batch(client, 64.0);
                batches += 1;
            }
        }
    }
    (packets, bytes, batches)
}

fn wall(server: &mut Harness, frames: usize) {
    let maps = server.world.master.global.maps_mut();
    for id in 0..frames as i32 {
        // 画墙的图是锁住的，每张图案不同。
        let mut data = MapItemSavedData::create_fresh(
            f64::from(id) * 128.0,
            0.0,
            0,
            true,
            false,
            "minecraft:overworld",
        );
        for x in 0..128 {
            for y in 0..128 {
                data.set_color(x, y, (x as i32 * 7 + y as i32 * 13 + id) as u8);
            }
        }
        maps.insert(id, data.locked());
    }
    maps.index = crate::map::MapIndex::new(frames as i32 - 1);
    server.world.publish_global();
}

fn hang(server: &mut Harness, id: usize) {
    let pos = BlockPos::new(
        (id % WIDTH) as i32 - 17,
        FLOOR + (id / WIDTH) as i32,
        WALL_Z,
    );
    server.set_block(pos.offset(0, 0, -1), blocks::STONE);
    let mut frame = Entity::item_frame(pos, Direction::South, false);
    if let EntityKind::ItemFrame(frame) = &mut frame.kind {
        frame.item = make_filled_map(id as i32);
    }
    server.spawn_entity(frame);
}

#[test]
#[ignore = "地图画墙固定负载 / a wall of framed maps"]
fn map_wall_load() {
    let frames = number_from_env("BENCH_FRAMES", 500);
    let players = number_from_env("BENCH_PLAYERS", 20);
    let ticks = number_from_env("BENCH_TICKS", 200);
    let carry = number_from_env("BENCH_CARRY", 0).min(players);
    let aligned = number_from_env("BENCH_ALIGNED", 0) == 1;
    let queued = number_from_env("BENCH_QUEUED", 1) == 1;
    let mut server = Harness::new_with_island_threads(VIEW, true, 0);
    if queued {
        server.world.master.port_mode = PortMode::Queued;
    }
    let mut sum = Checksum(0xcbf2_9ce4_8422_2325);
    let mut clients = Vec::new();
    for index in 0..players {
        let client = server.join_with(&format!("bot{index}"), client_requesting(VIEW as i8));
        server.tick();
        server.confirm_teleport(&client);
        server.load_player(&client);
        server.move_to_position(
            &client,
            Vec3::new(
                -10.5 + (index % 20) as f64 * 1.5,
                SPAWN_Y,
                -4.5 + (index / 20) as f64 * 1.5,
            ),
        );
        clients.push(client);
    }
    let mut quiet = 0;
    for _ in 0..2000 {
        server.tick();
        let (_, _, batches) = receive(&server, &clients, 0, &mut sum);
        quiet = if batches == 0 { quiet + 1 } else { 0 };
        if quiet >= 5 {
            break;
        }
    }
    assert!(quiet >= 5, "区块没有发完");
    wall(&mut server, frames);
    let mut hung = 0;
    // 挂满以后再走 60 刻：整图都发出去，标记包的节拍（每 5 次一发）也稳定下来。
    let (mut first_packets, mut first_bytes) = (0, 0);
    for tick in 0..70_u64 {
        let target = if aligned || tick >= 9 {
            frames
        } else {
            frames * (tick as usize + 1) / 10
        };
        while hung < target {
            hang(&mut server, hung);
            hung += 1;
        }
        server.tick();
        let (packets, bytes, _) = receive(&server, &clients, tick, &mut sum);
        first_packets += packets;
        first_bytes += bytes;
    }
    for (index, client) in clients.iter().enumerate().take(carry) {
        let region = server.region();
        let player = region.players.get_mut(&client.id).expect("在场");
        player.inventory.slots[36] = make_filled_map((index % frames.max(1)) as i32);
        player.inventory.slots[37] = ItemStack::empty();
        player.inventory.selected = 0;
    }
    let mut samples = Vec::with_capacity(ticks);
    let (mut packets, mut bytes, mut instructions) = (0, 0, 0);
    let (mut allocations, mut allocated) = (0, 0);
    for tick in 0..ticks as u64 {
        for (index, client) in clients.iter().enumerate().take(carry) {
            let x = -10.5 + ((tick / 2 + index as u64) % 20) as f64;
            server.move_to_position(client, Vec3::new(x, SPAWN_Y, 0.5));
        }
        let before = process_counters();
        let started = Instant::now();
        let ((), count, size) = alloc_count::allocated(|| server.tick());
        samples.push(started.elapsed().as_nanos() as u64);
        if let Some((a, b)) = before.zip(process_counters()) {
            instructions += b.0 - a.0;
        }
        allocations += count;
        allocated += size;
        let (p, b, _) = receive(&server, &clients, 1000 + tick, &mut sum);
        packets += p;
        bytes += b;
    }
    let mean = samples.iter().sum::<u64>() as f64 / samples.len() as f64 / 1e6;
    samples.sort_unstable();
    println!(
        "map-wall frames={frames} players={players} carry={carry} aligned={aligned} \
         queued={queued} ticks={ticks} mean_ms={mean:.3} p50_ms={:.3} max_ms={:.3} \
         minstr={:.3} allocs={:.0} alloc_kb={:.1} first={first_packets}/{first_bytes} \
         packets={packets} bytes={bytes} checksum={:016x}",
        quantile_ms(&samples, 0.5),
        quantile_ms(&samples, 1.0),
        instructions as f64 / ticks as f64 / 1e6,
        allocations as f64 / ticks as f64,
        allocated as f64 / ticks as f64 / 1024.0,
        sum.0,
    );
}
