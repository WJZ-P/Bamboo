//! `execute-oracle` 命令方块那一段的 Rust 侧重放：和 Java `CommandBlockCases` 同一个小世界
//! （超平坦、一名 OP、两头牛、`result` 计分项），照脚本跑命令、按刻跑计划刻，逐刻采样。
//!
//! The Rust side of the command block part of `execute-oracle`: the same small world as Java
//! `CommandBlockCases` (superflat, one operator, two cows, a `result` objective), running the
//! script's commands and the scheduled ticks tick by tick and sampling every tick.

use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
use uuid::Uuid;

use crate::{
    command,
    global::{GameTime, Global},
    global_port::GlobalPort,
    inbound::PlayerId,
    player::Player,
    region::Region,
};

/// 一个命令方块这一刻的字段；`last_output` 是 `decompose_component` 的展开，时间戳抹成
/// `TT:TT:TT`，没有输出时是空串。
///
/// One command block's fields this tick; `last_output` is the `decompose_component` text with
/// the time stamp masked as `TT:TT:TT`, empty without an output.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandBlockFields {
    pub success_count: i32,
    pub last_output: String,
    pub powered: bool,
    pub condition_met: bool,
    pub automatic: bool,
    pub last_execution: i64,
}

/// 一刻的采样：方块状态 ID、`#total` 的分数、每个命令方块（这一格不是命令方块时 `None`）、
/// 每个比较器的输出。
///
/// One tick's sample: block state ids, the `#total` score, every command block (`None` when
/// the cell is no command block) and every comparator's output.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandBlockSample {
    pub blocks: Vec<u32>,
    pub score: i32,
    pub command_blocks: Vec<Option<CommandBlockFields>>,
    pub comparators: Vec<i32>,
}

/// 照脚本重放一道题，返回第 0 刻到第 `ticks` 刻的采样。脚本用 ` ;; ` 隔开：普通的一段在第 0 刻
/// 之前跑，`@N 命令` 在第 N 刻的计划刻之前跑。
///
/// Replay one case from its script and return the samples of ticks 0 to `ticks`. The script is
/// split on ` ;; `: a plain part runs before tick 0, `@N command` before tick N's scheduled
/// ticks.
pub fn replay_command_blocks(
    script: &str,
    ticks: usize,
    command_blocks: &[[i32; 3]],
    blocks: &[[i32; 3]],
    comparators: &[[i32; 3]],
) -> Vec<CommandBlockSample> {
    let mut global = Global::default();
    let mut region = Region::new(2, 20, false);
    let id = PlayerId(1);
    let mut player = Player::new(
        id,
        Uuid::from_u128(1),
        "Kitten".to_owned(),
        GameMode::Creative,
        ClientInformation::default(),
        Vec3::new(8.5, -60.0, 8.5),
    );
    player.permission_level = 2;
    player.is_op = true;
    region.insert_player(player);
    region
        .entities
        .spawn(Entity::cow(Vec3::new(2.5, -60.0, 2.5)));
    region
        .entities
        .spawn(Entity::cow(Vec3::new(6.5, -60.0, 6.5)));
    for setup in [
        "scoreboard objectives add result dummy",
        "scoreboard players set #total result 0",
    ] {
        command::on_command_public(&mut global, &mut region, id, setup);
    }
    global.publish(&mut region);
    region.start_clock(GameTime(0));
    let parts: Vec<(usize, &str)> = script
        .split(" ;; ")
        .map(|part| {
            part.strip_prefix('@')
                .and_then(|rest| rest.split_once(' '))
                .and_then(|(tick, command)| Some((tick.parse().ok()?, command)))
                .unwrap_or((0, part))
        })
        .collect();
    let mut samples = Vec::with_capacity(ticks + 1);
    for tick in 0..=ticks {
        for &(at, line) in &parts {
            if at == tick {
                command::on_command_public(&mut global, &mut region, id, line);
                global.publish(&mut region);
            }
        }
        if tick > 0 {
            region.advance_tick();
            crate::interaction::run_block_ticks(&mut GlobalPort::Direct(&mut global), &mut region);
        }
        region.links.flush();
        samples.push(sample(
            &global,
            &region,
            command_blocks,
            blocks,
            comparators,
        ));
    }
    samples
}

fn sample(
    global: &Global,
    region: &Region,
    command_blocks: &[[i32; 3]],
    blocks: &[[i32; 3]],
    comparators: &[[i32; 3]],
) -> CommandBlockSample {
    let pos = |[x, y, z]: [i32; 3]| BlockPos::new(x, y, z);
    CommandBlockSample {
        blocks: blocks
            .iter()
            .map(|&at| region.chunks.block(pos(at)).unwrap_or(0))
            .collect(),
        score: global
            .scoreboard()
            .score_value("#total", "result")
            .unwrap_or(0),
        command_blocks: command_blocks
            .iter()
            .map(|&at| {
                let at = pos(at);
                let state = super::state_at(region, at)?;
                if !super::is_command_block(state) {
                    return None;
                }
                let fresh = super::CommandBlockData::fresh(state);
                let record = region.command_blocks.get(&at).unwrap_or(&fresh);
                Some(CommandBlockFields {
                    success_count: record.success_count,
                    last_output: record
                        .last_output
                        .as_ref()
                        .map(|output| mask_time(&command::decompose_component(output)))
                        .unwrap_or_default(),
                    powered: record.powered,
                    condition_met: record.condition_met,
                    automatic: record.automatic,
                    last_execution: record.last_execution,
                })
            })
            .collect(),
        comparators: comparators
            .iter()
            .map(|&at| region.redstone.comparator_output(pos(at)))
            .collect(),
    }
}

/// `L[[HH:mm:ss] ]…` 的时间换成 `TT:TT:TT`，和 Java `CommandBlockCases.stripTime` 一样。
///
/// Mask the time of `L[[HH:mm:ss] ]…` as `TT:TT:TT`, like Java `CommandBlockCases.stripTime`.
fn mask_time(decomposed: &str) -> String {
    const PREFIX: &str = "L[[";
    let bytes = decomposed.as_bytes();
    if decomposed.starts_with(PREFIX)
        && bytes.len() >= PREFIX.len() + 8
        && bytes[PREFIX.len() + 2] == b':'
        && bytes[PREFIX.len() + 5] == b':'
        && decomposed.is_char_boundary(PREFIX.len() + 8)
    {
        return format!("{PREFIX}TT:TT:TT{}", &decomposed[PREFIX.len() + 8..]);
    }
    decomposed.to_owned()
}
