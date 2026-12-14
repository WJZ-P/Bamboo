//! `execute-oracle` 里的命令方块对拍。
//!
//! Java 侧 `CommandBlockCases.java` 在带邻居更新、方块实体和官方 `LevelTicks` 的假世界里按脚本
//! 放命令方块、按刻通电，跑官方的计划刻（`CommandBlock.tick`），逐刻输出方块、`#total` 的分数、
//! 每个命令方块的 `SuccessCount` / `LastOutput`（时间戳抹掉）/ `powered` / `conditionMet` /
//! `auto` / `LastExecution` 和比较器读数；Rust 侧用 `mc_bamboo_game::replay_command_blocks`
//! 照同一份脚本重放，逐刻逐项比较。
//!
//! The command block part of `execute-oracle`. The Java side `CommandBlockCases.java` builds
//! command blocks from a script in a fake level with neighbour updates, block entities and the
//! official `LevelTicks`, powers them on given ticks, runs the official scheduled ticks
//! (`CommandBlock.tick`) and emits, per tick, blocks, the `#total` score, every command block's
//! `SuccessCount` / `LastOutput` (time stamp masked) / `powered` / `conditionMet` / `auto` /
//! `LastExecution`, and comparator readings. The Rust side replays the same script with
//! `mc_bamboo_game::replay_command_blocks` and compares every field of every tick.

use serde_json::{Value as Json, json};

/// Java 侧必须输出的题。 / The cases the Java side must emit.
pub(crate) const CASES: &[&str] = &[
    "impulse_setblock",
    "chain_conditional_success",
    "chain_conditional_failure",
    "repeating_powered",
    "repeating_auto",
    "repeating_conditional",
    "chain_too_long",
    "chain_loop_once",
    "chain_loop_without_last_execution",
    "chain_fresh_is_automatic",
    "chain_needs_power",
    "failed_command_comparator",
    "read_own_success",
    "read_own_output",
    "same_tick_removal",
    "same_tick_later_tick_sees_command",
    "searge",
    "untracked_output",
    "command_blocks_disabled",
    "say",
    "data_merge_chest_comparator",
    "clone_automatic",
    "clone_move_neighbor",
    "clone_move_comparator",
];

/// 比一道 `command_block_case`：一致时 `None`，不一致时给出第一处差异。
///
/// Compare one `command_block_case`: `None` when it matches, else the first difference.
pub(crate) fn compare(value: &Json) -> Result<(String, Option<String>), String> {
    let name = value
        .get("name")
        .and_then(Json::as_str)
        .ok_or("command block case without a name")?
        .to_owned();
    let script = value
        .get("script")
        .and_then(Json::as_str)
        .ok_or("command block case without a script")?
        .to_owned();
    let ticks = value
        .get("ticks")
        .and_then(Json::as_u64)
        .ok_or("command block case without ticks")? as usize;
    let positions = |key: &str| -> Result<Vec<[i32; 3]>, String> {
        value
            .get(key)
            .and_then(Json::as_array)
            .ok_or_else(|| format!("command block case without {key}"))?
            .iter()
            .map(|pos| {
                let pos = pos.as_array().ok_or("bad position")?;
                let mut out = [0; 3];
                for (slot, coordinate) in out.iter_mut().zip(pos) {
                    *slot = coordinate
                        .as_i64()
                        .and_then(|value| i32::try_from(value).ok())
                        .ok_or("bad coordinate")?;
                }
                Ok(out)
            })
            .collect()
    };
    let command_blocks = positions("command_blocks")?;
    let blocks = positions("blocks")?;
    let comparators = positions("comparators")?;
    let expected = value
        .get("samples")
        .and_then(Json::as_array)
        .ok_or("command block case without samples")?
        .clone();
    let ours = replay_on_large_stack(script, ticks, command_blocks, blocks, comparators)?;
    if ours.len() != expected.len() {
        return Ok((
            name.clone(),
            Some(format!(
                "{name}: java has {} samples, rust {}",
                expected.len(),
                ours.len()
            )),
        ));
    }
    for (tick, (java, rust)) in expected.iter().zip(&ours).enumerate() {
        if java != rust {
            return Ok((
                name.clone(),
                Some(format!("{name} tick {tick}: java {java}, rust {rust}")),
            ));
        }
    }
    Ok((name, None))
}

/// 重放一道题，样本写成和 Java 一样的 JSON。
///
/// Replay one case, writing the samples as the same JSON the Java side emits.
fn replay_on_large_stack(
    script: String,
    ticks: usize,
    command_blocks: Vec<[i32; 3]>,
    blocks: Vec<[i32; 3]>,
    comparators: Vec<[i32; 3]>,
) -> Result<Vec<Json>, String> {
    const STACK: usize = 64 << 20;
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            let _bound = mc_bamboo_data::world_data::bind_built_in();
            mc_bamboo_game::replay_command_blocks(
                &script,
                ticks,
                &command_blocks,
                &blocks,
                &comparators,
            )
            .into_iter()
            .map(|sample| {
                json!({
                    "blocks": sample.blocks,
                    "score": sample.score,
                    "command_blocks": sample
                        .command_blocks
                        .iter()
                        .map(|fields| match fields {
                            None => Json::Null,
                            Some(fields) => json!({
                                "success": fields.success_count,
                                "output": fields.last_output,
                                "powered": fields.powered,
                                "condition_met": fields.condition_met,
                                "auto": fields.automatic,
                                "last_execution": fields.last_execution,
                            }),
                        })
                        .collect::<Vec<_>>(),
                    "comparators": sample.comparators,
                })
            })
            .collect()
        })
        .map_err(|error| format!("cannot start the replay thread: {error}"))?
        .join()
        .map_err(|_| "the command block replay panicked".to_owned())
}
