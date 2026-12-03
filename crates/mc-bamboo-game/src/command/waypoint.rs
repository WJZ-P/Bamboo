//! 定位栏发射方的命令。 / Locator bar transmitter commands.

use super::{
    CommandWorld,
    feedback::{self, CommandFail, fail},
    select, source,
};
use crate::{global::Global, inbound::PlayerId, waypoints};
use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_core::BlockPos;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::text::Component;

pub(super) fn list(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    _: &ParsedCommand,
) -> Result<(), CommandFail> {
    let dim = world.dim.key();
    let mut entries = Vec::new();
    for row in waypoints::transmitters(world, &global.waypoint_board(), global.scoreboard()) {
        let name = row.name;
        let color = row.color;
        let BlockPos { x, y, z } = BlockPos::containing(row.position);
        entries.push(
            name.suggest_command(&format!("/execute in {dim} run tp @s {x} {y} {z}"))
                .hover_show_text(Component::translate("chat.coordinates.tooltip", []))
                .with_entry(
                    "color",
                    Tag::String(format!("#{:06X}", color.unwrap_or(-1) & 0xffffff)),
                ),
        );
    }
    let count = entries.len();
    let message = if count == 0 {
        Component::translate("commands.waypoint.list.empty", [dim.into()])
    } else {
        let list = crate::scoreboard::format_list(&entries);
        Component::translate_typed(
            "commands.waypoint.list.success",
            [(count as i32).into(), dim.into(), list.into()],
        )
    };
    feedback::success(world, id, message, false);
    feedback::set_count(count);
    Ok(())
}

pub(super) fn modify(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    style: bool,
) -> Result<(), CommandFail> {
    let selector = parsed
        .get("waypoint")
        .and_then(Value::as_entity)
        .ok_or_else(|| fail("argument.waypoint.invalid"))?;
    let target = select::one_target(world, id, source::level(world, id), selector)?;
    let mut rgb = None;
    let message = if style {
        Component::translate("commands.waypoint.modify.style", [])
    } else if let Some(named) = parsed.get("color").and_then(Value::as_team_color) {
        rgb = Some(if named.0 == 0 {
            0
        } else {
            waypoints::team_rgb(named.0)
        });
        Component::translate(
            "commands.waypoint.modify.color",
            [Component::text(named.name())
                .with_entry("color", Tag::String(named.name().to_owned()))
                .into()],
        )
    } else if let Some(n) = parsed.get("color").and_then(Value::as_integer) {
        rgb = Some(n);
        let hex = format!("{:06X}", n & 0xffffff);
        Component::translate(
            "commands.waypoint.modify.color",
            [Component::text(&hex)
                .with_entry("color", Tag::String(format!("#{hex}")))
                .into()],
        )
    } else {
        Component::translate("commands.waypoint.modify.color.reset", [])
    };
    let changed = waypoints::modify(global, world, target, |icon| {
        if style {
            icon.style = parsed
                .get("style")
                .and_then(Value::as_str)
                .filter(|s| *s != "minecraft:default")
                .map(Into::into);
        } else {
            icon.color = rgb;
        }
    });
    if !changed {
        return Err(fail("argument.waypoint.invalid"));
    }
    feedback::success(world, id, message, false);
    feedback::set_result(0);
    Ok(())
}

/// 对拍同一刻每条路标命令的反馈、返回值和接收方线字节。
///
/// Collect feedback, results and receiver wire bytes for consecutive commands in one tick.
#[cfg(feature = "oracle-samples")]
pub fn replay_waypoints(lines: &[&str]) -> serde_json::Value {
    use mc_bamboo_data::registries::attribute;
    use mc_bamboo_protocol::packet::{
        ClientboundPacket,
        play::{SystemChat, TrackedWaypoint},
    };
    let mut scene = super::test_support::Scene::new(&[("Kitten", 2), ("Receiver", 0)]);
    let transmitter = scene.id(0);
    scene
        .region
        .players
        .get_mut(&transmitter)
        .expect("发射方已创建")
        .set_position(
            &mut scene.region.player_grid,
            mc_bamboo_core::Vec3::new(8.5, -60.0, 8.5),
        );
    for (i, coord) in [2.5, 6.5].into_iter().enumerate() {
        let cow = mc_bamboo_blocks::entity::Entity::by_mob_type(
            mc_bamboo_blocks::entity::mob::MobType::Cow,
            mc_bamboo_core::Vec3::new(coord, -60.0, coord),
        );
        let uid = scene.region.entities.spawn(cow);
        scene.region.entities.with_mut(uid, |entity| {
            entity.first_tick = false;
            if let Some(mob) = entity.kind.mob_mut() {
                mob.uuid = *uuid::Uuid::from_u128(100 + i as u128).as_bytes();
            }
        });
    }
    let receiver = scene.id(1);
    for player in scene.region.players.values_mut() {
        player.entity_ticks = 2;
    }
    let r = scene
        .region
        .players
        .get_mut(&receiver)
        .expect("接收方已创建");
    r.attributes
        .set_base(attribute::WAYPOINT_TRANSMIT_RANGE, 0.0);
    r.set_position(
        &mut scene.region.player_grid,
        mc_bamboo_core::Vec3::new(900.5, -60.0, 8.5),
    );
    let mut reports = Vec::new();
    waypoints::tick(&mut scene.region, &mut reports);
    scene.global.apply_waypoints(reports);
    scene.region.global.waypoints = scene.global.waypoint_board();
    waypoints::tick(&mut scene.region, &mut Vec::new());
    scene.region.links.flush();
    for (_, sink) in &scene.players {
        sink.take_frames();
    }
    let mut steps = Vec::new();
    for &line in lines {
        let mut packets = Vec::new();
        let command = if let Some((setup, measured)) = line.split_once(" ;; ") {
            scene.run(setup);
            packets.extend(scene.packets(1, TrackedWaypoint::ID).map(<[u8]>::to_vec));
            let mut reports = Vec::new();
            waypoints::tick(&mut scene.region, &mut reports);
            scene.global.apply_waypoints(reports);
            scene.region.global.waypoints = scene.global.waypoint_board();
            waypoints::tick(&mut scene.region, &mut Vec::new());
            scene.region.links.flush();
            packets.extend(
                scene.players[1]
                    .1
                    .take_frames()
                    .into_iter()
                    .filter_map(|(id, bytes)| (id == TrackedWaypoint::ID).then_some(bytes)),
            );
            measured
        } else {
            line
        };
        let (_, result) = scene.run(command);
        let feedback: Vec<_> = scene.received[0]
            .iter()
            .filter(|(id, _)| *id == SystemChat::ID)
            .map(|(_, bytes)| {
                let mut reader =
                    mc_bamboo_nbt::Reader::new(bytes, mc_bamboo_nbt::Accounter::unlimited());
                mc_bamboo_loot::tag_to_json(&reader.tag().expect("系统消息应可解码"))
            })
            .collect();
        packets.extend(scene.packets(1, TrackedWaypoint::ID).map(<[u8]>::to_vec));
        steps.push(
            serde_json::json!({"line":line,"result":result,"feedback":feedback,"packets":packets}),
        );
    }
    serde_json::json!({"type":"waypoint","steps":steps})
}

/// 对拍外维管理器的首次连接、重登与原维度离开后的重连。
/// Compare foreign tracking, re-registration and reconnection after native removal.
#[cfg(feature = "oracle-samples")]
pub fn replay_foreign_waypoint() -> Vec<Vec<Vec<u8>>> {
    use mc_bamboo_core::{DimId, Vec3};
    use mc_bamboo_data::registries::attribute;
    use mc_bamboo_protocol::packet::{ClientboundPacket, play::TrackedWaypoint};
    let scene = super::test_support::Scene::new(&[("Kitten", 2), ("Receiver", 0)]);
    let source = scene.id(0);
    let receiver = scene.id(1);
    let sink = scene.players[1].1.clone();
    let mut home = scene.region;
    let mut global = scene.global;
    let mut nether = super::dims_replay::other_dimension(DimId::Nether, &home);
    let end = super::dims_replay::other_dimension(DimId::End, &home);
    let player = home.players.get_mut(&source).expect("发射方");
    player.entity_ticks = 2;
    player.set_position(&mut home.player_grid, Vec3::new(8.5, -60.0, 8.5));
    let mut watcher = home.remove_player(receiver).expect("接收方");
    home.links.remove(receiver);
    watcher.dim = DimId::Nether;
    watcher.entity_ticks = 2;
    watcher
        .attributes
        .set_base(attribute::WAYPOINT_TRANSMIT_RANGE, 0.0);
    watcher.set_position(&mut nether.player_grid, Vec3::new(900.5, -60.0, 8.5));
    nether.insert_player(watcher);
    nether.links.add(receiver, Box::new(sink.clone()));
    let mut shares = [home, nether, end];
    for region in &mut shares {
        global.publish(region);
    }
    let take = || {
        sink.take_frames()
            .into_iter()
            .filter_map(|(id, bytes)| (id == TrackedWaypoint::ID).then_some(bytes))
            .collect()
    };
    let mut packets = Vec::new();
    for _ in 0..2 {
        super::dims_replay::run(
            &mut global,
            &mut shares,
            source,
            "execute in minecraft:the_nether run waypoint modify @s color red",
        );
        packets.push(take());
    }
    shares[0].remove_player(source);
    global.remove_waypoint(source);
    let nether = &mut shares[1];
    global.publish(nether);
    nether
        .players
        .get_mut(&receiver)
        .expect("接收方")
        .waypoints
        .leave(&mut nether.links, receiver);
    nether.links.flush();
    sink.take_frames();
    waypoints::tick(nether, &mut Vec::new());
    nether.links.flush();
    packets.push(take());
    packets
}
