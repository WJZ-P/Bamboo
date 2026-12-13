//! 打开或关闭选中玩家的对话框。
//!
//! Open or clear dialogs for selected players.

use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_protocol::{
    packet::dialog::{ClearDialog, ShowDialog, registered_id},
    text::Component,
};

use super::{
    CommandWorld,
    feedback::{self, CommandFail, fail},
    select, source,
};
use crate::{global_port::GlobalPort, inbound::PlayerId, links::encode_frames};

pub(super) fn run(
    _port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let selector = parsed
        .get("targets")
        .and_then(Value::as_entity)
        .ok_or_else(|| fail("command.failed"))?;
    let targets = select::players(region, id, source::level(region, id), selector)?;
    let (frames, action) = match parsed.get("dialog") {
        Some(Value::String(name)) => {
            let index = registered_id(name)
                .ok_or_else(|| fail("argument.resource_or_id.no_such_element"))?;
            (encode_frames(&ShowDialog::Registered(index)), "show")
        }
        Some(Value::Nbt(tag)) => (encode_frames(&ShowDialog::Inline(tag)), "show"),
        None => (encode_frames(&ClearDialog), "clear"),
        _ => return Err(fail("command.failed")),
    };
    for &target in &targets {
        region.links.send_frames(target, &frames);
    }
    let message = if let [target] = targets.as_slice() {
        let owner = region.region_of(select::Target::Player(*target));
        let player = owner
            .players
            .get(target)
            .ok_or_else(|| fail("argument.entity.notfound.player"))?;
        let name = crate::player_death::player_display_name(
            &owner.global.scoreboard,
            &player.name,
            *player.uuid.as_bytes(),
        );
        Component::translate(format!("commands.dialog.{action}.single"), [name.into()])
    } else {
        Component::translate(
            format!("commands.dialog.{action}.multiple"),
            [(targets.len() as i32).into()],
        )
    };
    feedback::success(region, id, message, true);
    feedback::set_count(targets.len());
    Ok(())
}

/// 对拍命令返回值、完整反馈和目标玩家收到的对话框包。
///
/// Replay a dialog command and collect its result, feedback and dialog packets.
#[cfg(feature = "oracle-samples")]
pub fn replay_dialog_command(line: &str) -> serde_json::Value {
    use mc_bamboo_protocol::packet::{
        ClientboundPacket,
        dialog::{ConfigurationClearDialog, ConfigurationShowDialog},
        play::SystemChat,
    };
    let mut scene = super::test_support::Scene::new(&[("Kitten", 2)]);
    let (_, result) = scene.run(line);
    let mut packets = Vec::new();
    let mut feedback = Vec::new();
    let mut config = Vec::new();
    for (id, bytes) in &scene.received[0] {
        match *id {
            SystemChat::ID => {
                let mut reader =
                    mc_bamboo_nbt::Reader::new(bytes, mc_bamboo_nbt::Accounter::unlimited());
                feedback.push(mc_bamboo_loot::tag_to_json(
                    &reader.tag().expect("有效的系统消息"),
                ));
            }
            ShowDialog::ID | ClearDialog::ID => {
                packets.push(bytes.clone());
                if *id == ClearDialog::ID {
                    let mut body = Vec::new();
                    ConfigurationClearDialog.write_body(&mut body);
                    config.push(body);
                } else if let Some((_, snbt)) = line.split_once(" {") {
                    let tag =
                        mc_bamboo_nbt::parse_snbt(&format!("{{{snbt}")).expect("对拍内联定义");
                    let tag = mc_bamboo_protocol::packet::dialog::inline_definition(&tag)
                        .expect("有效的对话框");
                    let mut body = Vec::new();
                    ConfigurationShowDialog(&tag).write_body(&mut body);
                    config.push(body);
                }
            }
            _ => {}
        }
    }
    serde_json::json!({"type": "dialog", "line": line, "result": result, "packets": packets, "config": config, "feedback": feedback})
}
