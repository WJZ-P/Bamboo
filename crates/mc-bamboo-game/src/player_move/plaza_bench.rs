//! 人多的广场：几百名玩家挤着走、挤着站时，玩家移动收尾（推挤、挤压伤害）的指令数。
//!
//! ```text
//! cargo test -p mc-bamboo-game --release --lib crowded_plaza -- --ignored --nocapture
//! ```
//!
//! A crowded plaza: instructions of the player tick end (pushing, cramming damage) with
//! hundreds of players walking or standing packed together.

use mc_bamboo_core::{ChunkPos, Vec3};
use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
use mc_bamboo_world::{column::ChunkColumn, store::ChunkStore};
use uuid::Uuid;

use crate::{inbound::PlayerId, player::Player, region::Region};

const PLAYERS: i32 = 400;
const TICKS: i32 = 400;

#[test]
#[ignore = "基准，用 release 手动跑"]
fn crowded_plaza() {
    // 每平方米 0.25、1、4 人；最后一档是 1 格见方里约 16 人，仍不到挤压上限 24。
    // 0.25, 1 and 4 players per square metre; the densest still stays under the limit of 24.
    for side in [40.0_f64, 20.0, 10.0] {
        for walking in [true, false] {
            let mut region = Region::new(2, 20, false);
            region.chunks = ChunkStore::loaded();
            for x in -1..=3 {
                for z in -1..=3 {
                    region
                        .chunks
                        .load(ChunkPos::new(x, z), Box::new(ChunkColumn::from_template()));
                }
            }
            region.chunks.finish_light_updates();
            region.tick_levels.disable();
            region.global.block_rules.max_entity_cramming = 24;
            region.global.ticking.runs_normally = true;
            let row = f64::from(PLAYERS).sqrt().ceil();
            let spot = |index: i32| {
                let step = side / row;
                Vec3::new(
                    f64::from(index % row as i32) * step + 0.5,
                    -60.0,
                    f64::from(index / row as i32) * step + 0.5,
                )
            };
            for index in 0..PLAYERS {
                let mut player = Player::new(
                    PlayerId(index + 1),
                    Uuid::from_u128(index as u128 + 1),
                    format!("Plaza{index}"),
                    GameMode::Survival,
                    ClientInformation::default(),
                    spot(index),
                );
                player.motion.mark_loaded();
                player.motion.tick_count = 10;
                region.insert_player(player);
            }
            let counters = crate::world::entity_phase_bench::process_counters();
            for tick in 0..TICKS {
                for (&id, player) in &mut region.players {
                    player.motion.travel_active = walking;
                    player.motion.delta = Vec3::default();
                    if walking {
                        // 走路的人每刻收一个移动包。 / A walker sends a move packet each tick.
                        player.motion.received_move_packets += 1;
                        let sway = f64::from((tick + id.0) % 8) * 0.05;
                        let at = spot(id.0 - 1);
                        player.set_position(
                            &mut region.player_grid,
                            at.add(Vec3::new(sway, 0.0, 0.0)),
                        );
                    }
                }
                super::finish_tick(&mut region);
            }
            let instructions = counters
                .zip(crate::world::entity_phase_bench::process_counters())
                .map_or(0, |(a, b)| b.0 - a.0);
            let hurt = region
                .players
                .values()
                .filter(|p| p.health.health < 20.0)
                .count();
            println!(
                "side={side} walking={walking}: {} instructions per player tick, hurt {hurt}",
                instructions / (PLAYERS as u64 * TICKS as u64)
            );
        }
    }
}
