//! 玩家后处理效果命令。 / Commands for player post-processing effects.

use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_protocol::text::{Component, TranslateArg};

use super::{
    CommandWorld,
    feedback::{self, CommandFail, fail},
    response::Tracker,
    select::{self, Target},
    source,
};
use crate::{global_port::GlobalPort, inbound::PlayerId};

pub(super) fn run(
    _: &mut GlobalPort<'_>,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    action: &'static str,
) -> Result<(), CommandFail> {
    let selector = parsed
        .get(if action == "list" {
            "target"
        } else {
            "targets"
        })
        .and_then(Value::as_entity)
        .ok_or_else(|| fail("command.failed"))?;
    let targets = select::players(world, id, source::level(world, id), selector)?;
    let effect = parsed.get("posteffect").and_then(Value::as_str);
    let mut tracker = Tracker::new();
    for target in targets {
        let region = world.region_of(Target::Player(target));
        let player = region
            .players
            .get_mut(&target)
            .ok_or_else(|| fail("argument.entity.notfound.player"))?;
        let effects = &mut player.post_effects;
        let changed = match (action, effect) {
            ("list", _) => {
                let count = effects.len();
                let name = crate::player_death::player_display_name(
                    &region.global.scoreboard,
                    &player.name,
                    *player.uuid.as_bytes(),
                );
                let message = if count == 0 {
                    Component::translate("commands.posteffect.list.empty", [name.into()])
                } else {
                    Component::translate_typed(
                        "commands.posteffect.list.success",
                        [
                            name.into(),
                            (count as i32).into(),
                            effects.join(", ").into(),
                        ],
                    )
                };
                feedback::success(world, id, message, false);
                feedback::set_count(count);
                return Ok(());
            }
            ("add", Some(effect)) if !effects.iter().any(|e| e == effect) => {
                effects.push(effect.to_owned());
                true
            }
            ("remove", Some(effect)) => {
                if let Some(index) = effects.iter().position(|e| e == effect) {
                    effects.remove(index);
                    true
                } else {
                    false
                }
            }
            ("clear", _) if !effects.is_empty() => {
                effects.clear();
                true
            }
            _ => false,
        };
        player.post_effects_dirty |= changed;
        tracker.track_bool(target, changed);
    }
    let (single, count) = tracker.non_zero();
    if count == 0 {
        return Err(fail(match action {
            "add" => "commands.posteffect.add.failed",
            "clear" => "commands.posteffect.clear.failed",
            _ => "commands.posteffect.remove.failed",
        }));
    }
    let mut args = Vec::<TranslateArg>::new();
    if let Some(effect) = effect {
        args.push(Component::text(effect).into());
    }
    let suffix = if let Some(&target) = single {
        let region = world.region_of(Target::Player(target));
        let player = region
            .players
            .get(&target)
            .ok_or_else(|| fail("argument.entity.notfound.player"))?;
        args.push(
            crate::player_death::player_display_name(
                &region.global.scoreboard,
                &player.name,
                *player.uuid.as_bytes(),
            )
            .into(),
        );
        "single"
    } else {
        args.push(count.into());
        "multiple"
    };
    feedback::success(
        world,
        id,
        Component::translate_typed(
            format!("commands.posteffect.{action}.success.{suffix}"),
            args,
        ),
        true,
    );
    feedback::set_result(tracker.total());
    Ok(())
}

/// 用真实命令和出站链路复放一组后处理命令。
///
/// Replay post-processing commands through their production handler and outbound link.
#[cfg(feature = "oracle-samples")]
pub fn replay_post_effects(lines: &[&str]) -> serde_json::Value {
    use mc_bamboo_protocol::packet::{
        ClientboundPacket,
        play::{PostEffects, SystemChat},
    };
    let mut scene = super::test_support::Scene::new(&[("Kitten", 2)]);
    let mut steps = Vec::new();
    for &line in lines {
        let (_, result) = scene.run(line);
        let feedback: Vec<_> = scene.received[0]
            .iter()
            .filter(|(id, _)| *id == SystemChat::ID)
            .map(|(_, bytes)| {
                let mut reader =
                    mc_bamboo_nbt::Reader::new(bytes, mc_bamboo_nbt::Accounter::unlimited());
                mc_bamboo_loot::tag_to_json(&reader.tag().expect("有效的系统消息"))
            })
            .collect();
        let id = scene.id(0);
        crate::player_effects::send_post_effects(&mut scene.region, id);
        scene.region.links.flush();
        let packet = scene.players[0]
            .1
            .take_frames()
            .into_iter()
            .find(|(id, _)| *id == PostEffects::ID)
            .map(|(_, bytes)| bytes);
        steps.push(
            serde_json::json!({"line":line,"feedback":feedback,"result":result,"packet":packet}),
        );
    }
    serde_json::json!({"type":"post_effects","steps":steps})
}
