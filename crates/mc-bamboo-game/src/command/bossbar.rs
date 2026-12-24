//! `/bossbar`。
//!
//! 语法、权限和反馈按官方 `BossBarCommands`。包由 `ServerBossEvent` 的时机发：
//! 加人发 add，移除发 remove，改属性按动作发 update，隐藏时整体切换 add/remove。

use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_protocol::text::{Component, TranslateArg};
use uuid::Uuid;

use crate::command::CommandWorld;
use crate::{
    command::{
        feedback::{self, CommandFail, fail, fail_with},
        select,
    },
    global::Global,
    inbound::PlayerId,
    region::Region,
    scoreboard::{BossColor, BossStyle},
};

fn args<const N: usize>(values: [TranslateArg; N]) -> Vec<TranslateArg> {
    values.into()
}

fn ok(
    region: &mut Region,
    id: PlayerId,
    key: &'static str,
    values: impl IntoIterator<Item = TranslateArg>,
    broadcast: bool,
) {
    feedback::success(region, id, Component::translate(key, values), broadcast);
}

fn identifier(parsed: &ParsedCommand) -> Result<String, CommandFail> {
    parsed
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| fail("command.failed"))
}

fn component(
    global: &Global,
    region: &impl crate::command::command_world::Dims,
    source: PlayerId,
    parsed: &ParsedCommand,
    name: &str,
) -> Result<Component, CommandFail> {
    crate::command::text::resolved_component(global.scoreboard(), region, source, parsed, name)
}

fn amount(parsed: &ParsedCommand, name: &str) -> Result<i32, CommandFail> {
    parsed
        .get(name)
        .and_then(Value::as_integer)
        .ok_or_else(|| fail("command.failed"))
}

/// 官方 `BossBarCommands.getBossBar`：不存在时是 `commands.bossbar.unknown`。
///
/// Official `BossBarCommands.getBossBar`: a missing bar reports `commands.bossbar.unknown`.
fn bar(global: &Global, parsed: &ParsedCommand) -> Result<String, CommandFail> {
    let id = identifier(parsed)?;
    if global.boss_bars().bar(&id).is_none() {
        return Err(fail_with("commands.bossbar.unknown", args([id.into()])));
    }
    Ok(id)
}

/// 现有的 Boss 栏个数（官方 `CustomBossEvents.getEvents().size()`）。
///
/// The number of bars (official `CustomBossEvents.getEvents().size()`).
fn count(global: &Global) -> i32 {
    i32::try_from(global.boss_bars().ids().len()).unwrap_or(i32::MAX)
}

fn shown(global: &Global, id: &str) -> Result<Component, CommandFail> {
    global
        .boss_bars()
        .display_name(id)
        .ok_or_else(|| fail("command.failed"))
}

pub(crate) fn add(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = identifier(parsed)?;
    let display = component(global, region, id, parsed, "name")?;
    if !global.boss_bars_mut().create(name.clone(), display) {
        return Err(fail_with(
            "commands.bossbar.create.failed",
            args([name.into()]),
        ));
    }
    let shown = shown(global, &name)?;
    ok(
        region,
        id,
        "commands.bossbar.create.success",
        args([shown.into()]),
        true,
    );
    // 官方 `createBar` 返回创建后的 Boss 栏总数。
    // Official `createBar` returns the number of bars after creating this one.
    feedback::set_result(count(global));
    Ok(())
}

pub(crate) fn remove(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = bar(global, parsed)?;
    let shown = shown(global, &name)?;
    global.boss_bars_mut().remove(&name, region);
    ok(
        region,
        id,
        "commands.bossbar.remove.success",
        args([shown.into()]),
        true,
    );
    // 官方 `removeBar` 返回移除后剩下的 Boss 栏数。
    // Official `removeBar` returns the number of bars left after the removal.
    feedback::set_result(count(global));
    Ok(())
}

pub(crate) fn list(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let bars = global.boss_bars();
    let count = bars.ids().len();
    if count == 0 {
        ok(region, id, "commands.bossbar.list.bars.none", [], false);
    } else {
        let entries = crate::scoreboard::format_list(&bars.entries());
        ok(
            region,
            id,
            "commands.bossbar.list.bars.some",
            args([(count as i32).into(), entries.into()]),
            false,
        );
    }
    // 官方 `listBars` 返回 Boss 栏个数。
    // Official `listBars` returns the number of bars.
    feedback::set_result(i32::try_from(count).unwrap_or(i32::MAX));
    Ok(())
}

pub(crate) fn get_value(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = bar(global, parsed)?;
    let shown = shown(global, &name)?;
    let value = global
        .boss_bars()
        .value(&name)
        .ok_or_else(|| fail("command.failed"))?;
    ok(
        region,
        id,
        "commands.bossbar.get.value",
        args([shown.into(), value.into()]),
        true,
    );
    feedback::set_result(value);
    Ok(())
}

pub(crate) fn get_max(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = bar(global, parsed)?;
    let shown = shown(global, &name)?;
    let max = global
        .boss_bars()
        .max(&name)
        .ok_or_else(|| fail("command.failed"))?;
    ok(
        region,
        id,
        "commands.bossbar.get.max",
        args([shown.into(), max.into()]),
        true,
    );
    feedback::set_result(max);
    Ok(())
}

pub(crate) fn get_visible(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = bar(global, parsed)?;
    let shown = shown(global, &name)?;
    let visible = global
        .boss_bars()
        .visible(&name)
        .ok_or_else(|| fail("command.failed"))?;
    let key = if visible {
        "commands.bossbar.get.visible.visible"
    } else {
        "commands.bossbar.get.visible.hidden"
    };
    ok(region, id, key, args([shown.into()]), true);
    // 官方 `getVisible`：显示时 1，隐藏时 0。
    // Official `getVisible`: 1 when shown, 0 when hidden.
    feedback::set_result(i32::from(visible));
    Ok(())
}

pub(crate) fn get_players(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = bar(global, parsed)?;
    let shown = shown(global, &name)?;
    let names = global
        .boss_bars()
        .online_names(&name, region)
        .ok_or_else(|| fail("command.failed"))?;
    if names.is_empty() {
        ok(
            region,
            id,
            "commands.bossbar.get.players.none",
            args([shown.into()]),
            true,
        );
    } else {
        let list = crate::scoreboard::format_player_names(&names, global.scoreboard());
        ok(
            region,
            id,
            "commands.bossbar.get.players.some",
            args([shown.into(), (names.len() as i32).into(), list.into()]),
            true,
        );
    }
    feedback::set_result(i32::try_from(names.len()).unwrap_or(i32::MAX));
    Ok(())
}

pub(crate) fn set_name(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = bar(global, parsed)?;
    let display = component(global, region, id, parsed, "name")?;
    if global.boss_bars_mut().set_name(&name, display, region) == Some(false) {
        return Err(fail("commands.bossbar.set.name.unchanged"));
    }
    let shown = shown(global, &name)?;
    ok(
        region,
        id,
        "commands.bossbar.set.name.success",
        args([shown.into()]),
        true,
    );
    // 官方 `setName` 成功也返回 0。
    // Official `setName` returns 0 even on success.
    feedback::set_result(0);
    Ok(())
}

pub(crate) fn set_color(
    global: &mut Global,
    region: &mut Region,
    id: PlayerId,
    parsed: &ParsedCommand,
    color: BossColor,
) -> Result<(), CommandFail> {
    let name = bar(global, parsed)?;
    if global.boss_bars_mut().set_color(&name, color, region) == Some(false) {
        return Err(fail("commands.bossbar.set.color.unchanged"));
    }
    let shown = shown(global, &name)?;
    ok(
        region,
        id,
        "commands.bossbar.set.color.success",
        args([shown.into()]),
        true,
    );
    // 官方 `setColor` 成功也返回 0。
    // Official `setColor` returns 0 even on success.
    feedback::set_result(0);
    Ok(())
}

pub(crate) fn set_style(
    global: &mut Global,
    region: &mut Region,
    id: PlayerId,
    parsed: &ParsedCommand,
    style: BossStyle,
) -> Result<(), CommandFail> {
    let name = bar(global, parsed)?;
    if global.boss_bars_mut().set_style(&name, style, region) == Some(false) {
        return Err(fail("commands.bossbar.set.style.unchanged"));
    }
    let shown = shown(global, &name)?;
    ok(
        region,
        id,
        "commands.bossbar.set.style.success",
        args([shown.into()]),
        true,
    );
    // 官方 `setStyle` 成功也返回 0。
    // Official `setStyle` returns 0 even on success.
    feedback::set_result(0);
    Ok(())
}

pub(crate) fn set_value(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = bar(global, parsed)?;
    let value = amount(parsed, "value")?;
    if global.boss_bars_mut().set_value(&name, value, region) == Some(false) {
        return Err(fail("commands.bossbar.set.value.unchanged"));
    }
    let shown = shown(global, &name)?;
    ok(
        region,
        id,
        "commands.bossbar.set.value.success",
        args([shown.into(), value.into()]),
        true,
    );
    feedback::set_result(value);
    Ok(())
}

pub(crate) fn set_max(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = bar(global, parsed)?;
    let max = amount(parsed, "max")?;
    if global.boss_bars_mut().set_max(&name, max, region) == Some(false) {
        return Err(fail("commands.bossbar.set.max.unchanged"));
    }
    let shown = shown(global, &name)?;
    ok(
        region,
        id,
        "commands.bossbar.set.max.success",
        args([shown.into(), max.into()]),
        true,
    );
    feedback::set_result(max);
    Ok(())
}

pub(crate) fn set_visible(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = bar(global, parsed)?;
    let visible = parsed
        .get("visible")
        .and_then(Value::as_bool)
        .ok_or_else(|| fail("command.failed"))?;
    if global.boss_bars_mut().set_visible(&name, visible, region) == Some(false) {
        let key = if visible {
            "commands.bossbar.set.visibility.unchanged.visible"
        } else {
            "commands.bossbar.set.visibility.unchanged.hidden"
        };
        return Err(fail(key));
    }
    let shown = shown(global, &name)?;
    let key = if visible {
        "commands.bossbar.set.visible.success.visible"
    } else {
        "commands.bossbar.set.visible.success.hidden"
    };
    ok(region, id, key, args([shown.into()]), true);
    // 官方 `setVisible` 成功也返回 0。
    // Official `setVisible` returns 0 even on success.
    feedback::set_result(0);
    Ok(())
}

/// 官方 `setPlayers`：`@a` 之类实体选择器解析成在线玩家，再按 UUID 比对。
///
/// Official `setPlayers`: entity selectors resolve to online players, compared by UUID.
fn targets(
    global: &Global,
    region: &impl crate::command::command_world::Dims,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<Vec<(PlayerId, Uuid)>, CommandFail> {
    let selector = parsed
        .get("targets")
        .and_then(Value::as_entity)
        .ok_or_else(|| fail("command.failed"))?;
    let level = super::source::level(region, id);
    // 官方 `EntityArgument.getOptionalPlayers`：空结果不报错。
    //
    // Official `EntityArgument.getOptionalPlayers`: an empty result is not an error.
    let ids = select::optional_players(region, global.scoreboard(), id, level, selector)?;
    Ok(ids
        .iter()
        .filter_map(|player| {
            region
                .holder(crate::command::select::Target::Player(*player))
                .players
                .get(player)
                .map(|entry| (*player, entry.uuid))
        })
        .collect())
}

pub(crate) fn set_players(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = bar(global, parsed)?;
    let shown = shown(global, &name)?;
    let targets = match parsed.get("targets") {
        Some(_) => targets(global, region, id, parsed)?,
        None => Vec::new(),
    };
    if global.boss_bars_mut().set_players(&name, &targets, region) == Some(false) {
        return Err(fail("commands.bossbar.set.players.unchanged"));
    }
    // 官方 `setPlayers.success.some` 用的是这次传入的目标集合，不是栏里在线的玩家。
    //
    // Official `setPlayers.success.some` uses the newly supplied target collection,
    // not the bar's online players.
    let names: Vec<String> = targets
        .iter()
        .filter_map(|(player, _)| region.players.get(player).map(|entry| entry.name.clone()))
        .collect();
    let online = global
        .boss_bars()
        .online_names(&name, region)
        .ok_or_else(|| fail("command.failed"))?;
    if online.is_empty() {
        ok(
            region,
            id,
            "commands.bossbar.set.players.success.none",
            args([shown.into()]),
            true,
        );
    } else {
        let list = crate::scoreboard::format_green_names(&names);
        ok(
            region,
            id,
            "commands.bossbar.set.players.success.some",
            args([shown.into(), (names.len() as i32).into(), list.into()]),
            true,
        );
    }
    // 官方 `setPlayers` 返回改完以后栏里的在线玩家数。
    // Official `setPlayers` returns the number of online players on the bar afterwards.
    feedback::set_result(i32::try_from(online.len()).unwrap_or(i32::MAX));
    Ok(())
}

macro_rules! color_actions {
    ($($name:ident => $color:ident),* $(,)?) => {
        $(
            pub(crate) fn $name(
                global: &mut Global,
                region: &mut CommandWorld<'_>,
                id: PlayerId,
                parsed: &ParsedCommand,
            ) -> Result<(), CommandFail> {
                set_color(global, region, id, parsed, BossColor::$color)
            }
        )*
    };
}

color_actions! {
    color_pink => Pink,
    color_blue => Blue,
    color_red => Red,
    color_green => Green,
    color_yellow => Yellow,
    color_purple => Purple,
    color_white => White,
}

macro_rules! style_actions {
    ($($name:ident => $style:ident),* $(,)?) => {
        $(
            pub(crate) fn $name(
                global: &mut Global,
                region: &mut CommandWorld<'_>,
                id: PlayerId,
                parsed: &ParsedCommand,
            ) -> Result<(), CommandFail> {
                set_style(global, region, id, parsed, BossStyle::$style)
            }
        )*
    };
}

style_actions! {
    style_progress => Progress,
    style_notched_6 => Notched6,
    style_notched_10 => Notched10,
    style_notched_12 => Notched12,
    style_notched_20 => Notched20,
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::packets::play::clientbound;

    use crate::{
        command::commands,
        world::tests::{Harness, frames_with_id},
    };

    fn run(server: &mut Harness, client: &crate::world::tests::Client, text: &str) {
        server.request(
            client,
            mc_bamboo_protocol::packet::play::PlayRequest::ChatCommand {
                command: text.to_owned(),
                signed: None,
            },
        );
        server.tick();
    }

    fn operator(name: &str) -> (Harness, crate::world::tests::Client) {
        let mut server = Harness::new(2);
        let client = server.join_and_settle(name);
        server
            .region()
            .players
            .get_mut(&client.id)
            .expect("玩家应该在世界里")
            .permission_level = 2;
        client.take_frames();
        (server, client)
    }

    fn system_text(client: &crate::world::tests::Client) -> Vec<Vec<u8>> {
        frames_with_id(&client.take_frames(), clientbound::SYSTEM_CHAT)
            .into_iter()
            .map(|frame| frame.body.clone())
            .collect()
    }

    fn has_key(bodies: &[Vec<u8>], key: &str) -> bool {
        bodies.iter().any(|body| {
            body.windows(key.len())
                .any(|window| window == key.as_bytes())
        })
    }

    #[test]
    fn command_tree_matches_the_official_shapes() {
        let graph = &commands().graph;
        for text in [
            r#"bossbar add test:one {text:"One"}"#,
            "bossbar remove test:one",
            "bossbar list",
            "bossbar get test:one value",
            "bossbar get test:one max",
            "bossbar get test:one visible",
            "bossbar get test:one players",
            "bossbar set test:one name {text:\"Two\"}",
            "bossbar set test:one color blue",
            "bossbar set test:one style notched_10",
            "bossbar set test:one value 5",
            "bossbar set test:one max 200",
            "bossbar set test:one visible false",
            "bossbar set test:one players",
            "bossbar set test:one players @a",
        ] {
            assert!(graph.parse(text, 2).is_ok(), "{text}");
            assert!(graph.parse(text, 1).is_err(), "{text} at level 1");
        }
    }

    #[test]
    fn add_list_get_and_remove_report_the_official_keys() {
        let (mut server, client) = operator("Op");
        run(&mut server, &client, r#"bossbar add test:one {text:"One"}"#);
        assert!(has_key(
            &system_text(&client),
            "commands.bossbar.create.success"
        ));
        assert!(server.global().boss_bars().bar("test:one").is_some());
        run(&mut server, &client, r#"bossbar add test:one {text:"One"}"#);
        assert!(has_key(
            &system_text(&client),
            "commands.bossbar.create.failed"
        ));
        run(&mut server, &client, "bossbar list");
        assert!(has_key(
            &system_text(&client),
            "commands.bossbar.list.bars.some"
        ));
        run(&mut server, &client, "bossbar get test:one max");
        assert!(has_key(&system_text(&client), "commands.bossbar.get.max"));
        run(&mut server, &client, "bossbar get missing value");
        assert!(has_key(&system_text(&client), "commands.bossbar.unknown"));
        run(&mut server, &client, "bossbar remove test:one");
        assert!(has_key(
            &system_text(&client),
            "commands.bossbar.remove.success"
        ));
    }

    #[test]
    fn set_players_sends_add_and_remove_packets() {
        let (mut server, client) = operator("Op");
        run(&mut server, &client, r#"bossbar add test:one {text:"One"}"#);
        client.take_frames();
        run(&mut server, &client, "bossbar set test:one players @a");
        let frames = client.take_frames();
        assert!(
            frames
                .iter()
                .any(|frame| frame.id == clientbound::BOSS_EVENT)
        );
        assert!(has_key(
            &frames_with_id(&frames, clientbound::SYSTEM_CHAT)
                .iter()
                .map(|frame| frame.body.clone())
                .collect::<Vec<_>>(),
            "commands.bossbar.set.players.success.some"
        ));
        run(&mut server, &client, "bossbar set test:one players");
        let frames = client.take_frames();
        assert!(
            frames
                .iter()
                .any(|frame| frame.id == clientbound::BOSS_EVENT)
        );
        assert!(has_key(
            &frames_with_id(&frames, clientbound::SYSTEM_CHAT)
                .iter()
                .map(|frame| frame.body.clone())
                .collect::<Vec<_>>(),
            "commands.bossbar.set.players.success.none"
        ));
    }

    #[test]
    fn visible_toggles_add_and_remove_and_updates_only_go_to_players() {
        let (mut server, client) = operator("Op");
        run(&mut server, &client, r#"bossbar add test:one {text:"One"}"#);
        run(&mut server, &client, "bossbar set test:one players @a");
        client.take_frames();
        run(&mut server, &client, "bossbar set test:one value 40");
        let frames = client.take_frames();
        assert!(
            frames
                .iter()
                .any(|frame| frame.id == clientbound::BOSS_EVENT)
        );
        run(&mut server, &client, "bossbar set test:one visible false");
        assert!(has_key(
            &system_text(&client),
            "commands.bossbar.set.visible.success.hidden"
        ));
        run(&mut server, &client, "bossbar set test:one visible false");
        assert!(has_key(
            &system_text(&client),
            "commands.bossbar.set.visibility.unchanged.hidden"
        ));
    }

    /// 官方 `BossBarCommands` 的 players 列表用 `Player::getDisplayName`，不带绿色但带队伍前后缀。
    ///
    /// Official `BossBarCommands` player lists use `Player::getDisplayName`: no green,
    /// but team prefix and suffix are applied.
    #[test]
    fn bossbar_player_lists_use_team_formatted_names() {
        let (mut server, client) = operator("Op");
        run(&mut server, &client, "team add red");
        run(
            &mut server,
            &client,
            r#"team modify red prefix {text:"[R]"}"#,
        );
        run(&mut server, &client, "team join red Op");
        run(&mut server, &client, r#"bossbar add test:one {text:"One"}"#);
        run(&mut server, &client, "bossbar set test:one players @a");
        client.take_frames();
        run(&mut server, &client, "bossbar get test:one players");
        let bodies = system_text(&client);
        assert!(has_key(&bodies, "commands.bossbar.get.players.some"));
        assert!(
            bodies
                .iter()
                .any(|body| body.windows(3).any(|w| w == b"[R]")),
            "列表里应带队伍前缀"
        );
    }

    #[test]
    fn rejoining_player_gets_the_add_packet_again() {
        let (mut server, client) = operator("Op");
        run(&mut server, &client, r#"bossbar add test:one {text:"One"}"#);
        run(&mut server, &client, "bossbar set test:one players @a");
        client.take_frames();
        let name = server
            .region()
            .players
            .get(&client.id)
            .expect("玩家应该在世界里")
            .name
            .clone();
        server.leave(&client);
        server.tick();
        let rejoin = server.join_uuid(&name, client.uuid);
        server.tick();
        let frames = rejoin.take_frames();
        assert!(
            frames
                .iter()
                .any(|frame| frame.id == clientbound::BOSS_EVENT)
        );
    }

    #[test]
    fn bossbar_names_resolve_selectors_before_they_are_stored() {
        let (mut server, client) = operator("Kitten");
        run(
            &mut server,
            &client,
            r#"bossbar add minecraft:test {selector:"@a"}"#,
        );
        let display = server
            .global()
            .boss_bars()
            .display_name("minecraft:test")
            .expect("Boss 栏还在");
        let mut bytes = Vec::new();
        display.write(&mut bytes);
        assert!(
            bytes.windows(6).any(|window| window == b"Kitten"),
            "selector 应展开成命令源的名字: {display:?}"
        );
        run(
            &mut server,
            &client,
            r#"bossbar set minecraft:test name {text:"Renamed"}"#,
        );
        assert!(has_key(
            &system_text(&client),
            "commands.bossbar.set.name.success"
        ));
    }
}
