//! 对拍主控命令入口的建包反馈、写回和耗时。
//! Replay creation feedback, stored scores and time at the controller command entry.

use std::{io, path::Path, time::Instant};

use mc_bamboo_core::Vec3;
use mc_bamboo_datapack::PackConfig;
use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
use uuid::Uuid;

use crate::{
    datapack::PackState, global::Global, inbound::PlayerId, player::Player, region::Region,
};

/// 一条主控命令及它后续两次读分的观察值。
/// Observations from a controller command and its two subsequent score reads.
pub struct CreationObservation {
    /// 命令执行期间发送的组件。
    /// Feedback components sent during execution.
    pub feedback: Vec<String>,
    /// 下一条读分命令看到的成功和结果。
    /// Success and result seen by the next score reads.
    pub scores: [i32; 2],
    /// 主控分派到命令返回的时间。
    /// Time from dispatch to return on the controller.
    pub elapsed: std::time::Duration,
}

/// 命令表里的这一项不是命令，而是让世界过一刻（函数阶段、游戏时间加一、计划事件）。
///
/// This entry of a command list is not a command but one tick of the world (the function
/// phase, the game time plus one, the scheduled events).
pub const TICK_STEP: &str = "@tick";

/// 在同一个世界逐条执行建包命令，下一条命令立即读取两种写回。
/// Execute creation commands in one world and immediately read both stored results.
pub fn replay_pack_create(
    folder: &Path,
    config: &PackConfig,
    commands: &[String],
) -> io::Result<Vec<CreationObservation>> {
    let mut global = Global::default();
    global.packs = PackState::open(Some(folder.to_path_buf()), config, 2)?;
    // 不经 `World` 直接开的包：像世界线程那样把这一代的标签和启动表绑到当前线程。
    // Packs opened without a `World`: bind this generation's tags and startup registries to
    // the current thread the way the world thread does.
    let _bound = global.packs.data.bind();
    let mut region = Region::new(2, 20, false);
    let id = PlayerId(1);
    let mut owner = Player::new(
        id,
        Uuid::from_u128(1),
        "Kitten".into(),
        GameMode::Creative,
        ClientInformation::default(),
        Vec3::new(8.5, -60.0, 8.5),
    );
    owner.permission_level = 4;
    owner.is_op = true;
    region.insert_player(owner);
    global.publish(&mut region);
    super::on_command_public(
        &mut global,
        &mut region,
        id,
        "scoreboard objectives add result dummy",
    );
    let mut observations = Vec::with_capacity(commands.len());
    for command in commands {
        for holder in ["#success", "#result"] {
            super::on_command_public(
                &mut global,
                &mut region,
                id,
                &format!("scoreboard players set {holder} result 19"),
            );
        }
        let before = crate::chat::oracle_feedback::len();
        let elapsed = if command == TICK_STEP {
            // 官方 `tickChildren` 先 `functionManager.tick()`（`#load` 只在重载后第一刻、再
            // `#tick`），然后 `ServerLevel.tickTime` 游戏时间加一、跑到期的计划事件。
            // Vanilla `tickChildren` first runs `functionManager.tick()` (`#load` only on the
            // first tick after a reload, then `#tick`), then `ServerLevel.tickTime` adds one
            // to the game time and runs the scheduled events that are due.
            let start = Instant::now();
            crate::datapack::tick(&mut global, &mut region);
            global.increment_game_time();
            super::function::tick_schedule(&mut global, &mut region);
            global.publish(&mut region);
            region.links.flush();
            start.elapsed()
        } else if command.starts_with("datapack create timed_action_") {
            let parsed = super::commands()
                .graph
                .parse(command, 4)
                .expect("valid create command");
            let mut world = super::CommandWorld::single(&mut region);
            let start = Instant::now();
            super::datapack::create(&mut global, &mut world, id, &parsed)
                .map_err(|_| io::Error::other(format!("creation failed: {command}")))?;
            start.elapsed()
        } else {
            let start = Instant::now();
            super::on_command_public(&mut global, &mut region, id, command);
            start.elapsed()
        };
        let feedback = crate::chat::oracle_feedback::from(before)
            .iter()
            .map(super::decompose_component)
            .collect();
        let mut observed = [0; 2];
        for (i, holder) in ["#success", "#result"].into_iter().enumerate() {
            super::on_command_public(
                &mut global,
                &mut region,
                id,
                &format!("scoreboard players operation #read result = {holder} result"),
            );
            observed[i] = global
                .scoreboard()
                .score_value("#read", "result")
                .expect("score set by previous command");
        }
        observations.push(CreationObservation {
            feedback,
            scores: observed,
            elapsed,
        });
    }
    Ok(observations)
}

/// 同一套回放给别的带包命令对拍用：在选中这些包的世界里逐条执行，每条命令报告反馈和
/// 它写回的两个分数。
///
/// The same replay for other comparisons of commands with packs: run the commands one by
/// one in a world with these packs selected and report each command's feedback and the
/// two scores it stored.
pub fn replay_pack_commands(
    folder: &Path,
    config: &PackConfig,
    commands: &[String],
) -> io::Result<Vec<CreationObservation>> {
    replay_pack_create(folder, config, commands)
}
