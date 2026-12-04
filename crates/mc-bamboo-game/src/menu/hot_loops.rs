//! 无包时三条热路径的计时循环：方块标签查询、方块掉落、附魔台选附魔。平时不跑
//! （`#[ignore]`），改动数据包、标签或战利品的所有权以后拿改前改后两棵树交替跑：
//!
//! ```text
//! cargo test --release -p mc-bamboo-game --lib -- --ignored --nocapture --test-threads 1 hot_loops
//! ```
//!
//! 每条循环重复若干轮，报最快一轮和中位数（每次调用的纳秒数）。机器上有别的负载时只看
//! 两棵树交替跑出来的相对值。
//!
//! Timing loops for three hot paths without data packs: block tag queries, block drops and
//! the enchanting table's selection. Ignored by default; after a change to the ownership
//! of data packs, tags or loot, run them alternately on the tree before and after the
//! change with the command above.
//!
//! Every loop repeats for a number of rounds and reports the fastest round and the median
//! in nanoseconds per call. On a loaded machine only the relative numbers of alternating
//! runs mean anything.

use std::{hint::black_box, time::Instant};

use mc_bamboo_blocks::{BlockState, LegacyRandom};
use mc_bamboo_data::{blocks, items, tags::block_tags};
use mc_bamboo_loot::{BlockDropParams, LevelView, LootStack, block_drops};
use mc_bamboo_protocol::item::ItemStack;

use super::enchantment;

const ROUNDS: usize = 15;

/// 没有世界数据的世界视图：掉落表用内置的那一份。
///
/// A level view without world data; loot tables are the built-in ones.
struct NoLevel;

impl LevelView for NoLevel {
    fn is_loaded(&self, _: i32, _: i32, _: i32) -> Option<bool> {
        Some(true)
    }

    fn block_state(&self, _: i32, _: i32, _: i32) -> Option<BlockState> {
        Some(BlockState::AIR)
    }

    fn biome(&self, _: i32, _: i32, _: i32) -> Option<i32> {
        Some(0)
    }

    fn can_see_sky(&self, _: i32, _: i32, _: i32) -> Option<bool> {
        Some(true)
    }

    fn is_raining(&self) -> Option<bool> {
        Some(false)
    }

    fn is_thundering(&self) -> Option<bool> {
        Some(false)
    }

    fn day_time(&self) -> Option<i64> {
        Some(0)
    }

    fn game_time(&self) -> Option<i64> {
        Some(0)
    }

    fn dimension(&self) -> Option<&'static str> {
        Some("minecraft:overworld")
    }
}

/// 跑 `ROUNDS` 轮 `round`（返回这一轮做了多少次调用），打印最快一轮和中位数。
///
/// Run `round` (which returns its number of calls) `ROUNDS` times and print the fastest
/// round and the median.
fn report(name: &str, mut round: impl FnMut() -> u64) {
    round();
    let mut per_call: Vec<f64> = (0..ROUNDS)
        .map(|_| {
            let start = Instant::now();
            let calls = round();
            start.elapsed().as_nanos() as f64 / calls.max(1) as f64
        })
        .collect();
    per_call.sort_by(f64::total_cmp);
    println!(
        "hot loop {name}: best {:.2} ns, median {:.2} ns per call",
        per_call[0],
        per_call[ROUNDS / 2]
    );
}

#[test]
#[ignore = "timing loop, run by hand"]
fn hot_loops_block_tag_queries() {
    let tags = [
        block_tags::LOGS,
        block_tags::LEAVES,
        block_tags::DIRT,
        block_tags::CROPS,
        block_tags::FIRE,
        block_tags::CLIMBABLE,
        block_tags::REPLACEABLE,
        block_tags::MINEABLE_PICKAXE,
    ];
    report("block tag query", || {
        let mut hits = 0_u64;
        let mut calls = 0_u64;
        for _ in 0..20 {
            for state in 0..blocks::TOTAL_STATES {
                let state = BlockState(black_box(state));
                for tag in tags {
                    hits += u64::from(state.is_tagged(tag));
                    calls += 1;
                }
            }
        }
        black_box(hits);
        calls
    });
}

#[test]
#[ignore = "timing loop, run by hand"]
fn hot_loops_block_drops() {
    // 每个方块的缺省状态，拿钻石镐挖。
    // The default state of every block, mined with a diamond pickaxe.
    let states: Vec<BlockState> = (0..blocks::TOTAL_STATES)
        .map(BlockState)
        .filter(|state| state.default_state() == *state)
        .collect();
    let level = NoLevel;
    let random = LegacyRandom::new(20261204);
    report("block drops", || {
        let mut stacks = 0_u64;
        for &state in &states {
            let params = BlockDropParams {
                state,
                pos: (0, 64, 0),
                level: &level,
                block_entity: None,
                breaker: None,
                tool: Some(LootStack::new(items::DIAMOND_PICKAXE, 1)),
                explosion_radius: None,
                luck: 0.0,
            };
            if let Ok(drops) = block_drops(&params, None, &random) {
                stacks += drops.len() as u64;
            }
        }
        black_box(stacks);
        states.len() as u64
    });
}

#[test]
#[ignore = "timing loop, run by hand"]
fn hot_loops_enchanting_selection() {
    let stacks = [
        ItemStack::new(items::DIAMOND_SWORD, 1),
        ItemStack::new(items::DIAMOND_PICKAXE, 1),
        ItemStack::new(items::BOW, 1),
        ItemStack::new(items::BOOK, 1),
        ItemStack::new(items::IRON_CHESTPLATE, 1),
    ];
    let random = LegacyRandom::new(0);
    report("enchanting selection", || {
        let mut picked = 0_u64;
        let mut calls = 0_u64;
        for seed in 0..40_i64 {
            for stack in &stacks {
                for level in [1, 8, 15, 22, 30] {
                    for slot in 0..3 {
                        random.set_seed(seed + i64::from(slot));
                        picked += enchantment::select(&random, stack, slot, level).len() as u64;
                        calls += 1;
                    }
                }
            }
        }
        black_box(picked);
        calls
    });
}
