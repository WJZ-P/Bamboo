//! 对拍 `/advancement`：在一个只有一位管理员的世界里走真正的命令入口。
//! Replay `/advancement` through the real command entry in a world with one operator.

use mc_bamboo_core::Vec3;
use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
use uuid::Uuid;

use crate::{global::Global, inbound::PlayerId, player::Player, region::Region};

/// 复放一行 `/advancement` 题：` ;; ` 前面是准备命令，后面是被量的命令。返回被量的那条
/// 命令发出的反馈（每条展开成「翻译键 + 参数」，用 `|` 连起来）和执行后已完成的进度
/// （按名字排序，用 `,` 连起来）。玩家叫 `Kitten`，和官方端的假玩家同名。
///
/// Replay one `/advancement` case: the part before ` ;; ` is a setup command, the part
/// after it is the measured one. Returns the feedback the measured command sent (each
/// message decomposed into "translation key + arguments", joined with `|`) and the
/// advancements completed afterwards (sorted by name, joined with `,`). The player is
/// called `Kitten`, like the fake player on the official side.
pub fn replay_advancement_command(line: &str) -> (String, String) {
    let mut global = Global::default();
    // 官方端把完成公告关掉了，这里也关。
    // The official side turns the completion announcement off, so does this one.
    global.rules_mut().assign(
        mc_bamboo_data::gamerules::SHOW_ADVANCEMENT_MESSAGES,
        "false",
    );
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
    let (setup, command) = match line.split_once(" ;; ") {
        Some((setup, command)) => (Some(setup), command),
        None => (None, line),
    };
    if let Some(setup) = setup {
        super::on_command_public(&mut global, &mut region, id, setup);
    }
    let mut feedback = Vec::new();
    super::on_command_public_feedback(&mut global, &mut region, id, command, &mut feedback);
    let source = region.global.data.advancements.clone();
    let tree = source.tree();
    let mut done: Vec<String> = region
        .players
        .get(&id)
        .map(|player| {
            player
                .advancements
                .progress
                .iter()
                .filter(|(_, progress)| progress.is_done())
                .map(|(index, _)| tree.nodes[*index].id.to_string())
                .collect()
        })
        .unwrap_or_default();
    done.sort_unstable();
    (feedback.join("|"), done.join(","))
}
