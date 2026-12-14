//! GameTest 接在真实的世界循环上：数据包里定义的测试经 `/test run` 放好结构、按刻推进，
//! 结果照官方 `ReportGameListener` 广播给在线玩家，汇总照 `TestSummaryDisplayer` 回给来源。
//!
//! GameTest on the real world loop: data-pack tests go through `/test run`, get their
//! structures placed and tick, and the results are broadcast to online players like vanilla
//! `ReportGameListener`, with the summary sent to the source like `TestSummaryDisplayer`.

use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_protocol::packet::play::PlayRequest;

use super::{
    datapack_tests::WorldDir,
    tests::{Client, Frame, Harness, frames_with_id},
};
use crate::{inbound::PlayerId, player::Player, region::Region};

/// 数据包：一个照 `always_pass` 跑的函数测试，一个结构里没有开始方块的方块测试（必然失败），
/// 一个可选的方块测试。
///
/// The data pack: a function test running `always_pass`, a block-based test whose structure
/// has no start block (so it fails), and an optional block-based test.
fn pack(dir: &WorldDir) {
    dir.write(
        "datapacks/probe/pack.mcmeta",
        r#"{"pack": {"description": "probe", "min_format": 121, "max_format": 121}}"#,
    );
    dir.write(
        "datapacks/probe/data/probe/test_instance/passes.json",
        r#"{"type": "minecraft:function", "function": "minecraft:always_pass",
            "environment": "minecraft:default", "structure": "minecraft:empty",
            "max_ticks": 5, "setup_ticks": 2}"#,
    );
    dir.write(
        "datapacks/probe/data/probe/test_instance/fails.json",
        r#"{"type": "minecraft:block_based", "environment": "minecraft:default",
            "structure": "minecraft:empty", "max_ticks": 5}"#,
    );
    dir.write(
        "datapacks/probe/data/probe/test_instance/optional.json",
        r#"{"type": "minecraft:block_based", "environment": {"type": "minecraft:all_of",
            "definitions": []}, "structure": "minecraft:empty", "max_ticks": 5,
            "required": false}"#,
    );
}

fn region_of(server: &mut Harness, id: PlayerId) -> &mut Region {
    let island = server
        .world
        .islands
        .island_of_player(id)
        .expect("玩家在某个岛上");
    &mut server.world.islands.get_mut(island).expect("在表里").region
}

fn player_mut(server: &mut Harness, id: PlayerId) -> &mut Player {
    region_of(server, id).players.get_mut(&id).expect("玩家在")
}

/// 系统消息的正文（UTF-8 原样，含 NBT 包装）。
///
/// System message bodies (raw UTF-8 including the NBT framing).
fn messages(frames: &[Frame]) -> Vec<String> {
    frames_with_id(frames, clientbound::SYSTEM_CHAT)
        .iter()
        .map(|frame| String::from_utf8_lossy(&frame.body).into_owned())
        .collect()
}

fn command(server: &mut Harness, client: &Client, line: &str) {
    server.request(client, PlayRequest::unsigned_command(line.to_owned()));
}

/// 推进到收到一条含 `needle` 的系统消息，返回一路收到的全部消息。
///
/// Tick until a system message containing `needle` arrives; returns every message seen.
fn tick_until(server: &mut Harness, client: &Client, needle: &str) -> Vec<String> {
    let mut seen = Vec::new();
    for _ in 0..200 {
        server.tick();
        let batch = messages(&client.take_frames());
        let found = batch.iter().any(|text| text.contains(needle));
        seen.extend(batch);
        if found {
            return seen;
        }
    }
    panic!("200 刻里没收到 {needle:?}：{seen:#?}");
}

fn position(seen: &[String], needle: &str) -> usize {
    seen.iter()
        .position(|text| text.contains(needle))
        .unwrap_or_else(|| panic!("没有 {needle:?}：{seen:#?}"))
}

#[test]
fn a_data_pack_test_runs_and_reports_pass_and_fail() {
    let dir = WorldDir::new("gametest");
    pack(&dir);
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    let client = server.join_and_settle("Tester");
    player_mut(&mut server, client.id).permission_level = 4;
    client.take_frames();

    command(&mut server, &client, "test run probe:*");
    let seen = tick_until(&mut server, &client, "commands.test.summary");
    // 开跑：`commands.test.run.running` 带 3；按环境分批，两批的开头各报一次。
    // Start: `commands.test.run.running` with 3; one start line per environment batch.
    let running = position(&seen, "commands.test.run.running");
    let batch = position(&seen, "commands.test.batch.starting");
    assert!(running < batch, "{seen:#?}");
    // `ReportGameListener`：通过的报 `<名> passed!`，必需的失败报 `<名> failed!`，
    // 可选的失败前面加 `(optional)`。失败原因是异常的 `getMessage`，也就是按服务端语言
    // 展开的 `test.error.tick`。
    // `ReportGameListener`: a pass says `<name> passed!`, a required failure
    // `<name> failed!`, an optional one is prefixed with `(optional)`. The reason is the
    // exception's `getMessage`, i.e. `test.error.tick` resolved in the server language.
    assert!(
        seen.iter()
            .any(|text| text.contains("probe:passes passed! (")),
        "{seen:#?}"
    );
    assert!(
        seen.iter().any(|text| text
            .contains("probe:fails failed! Test structure missing Start block on tick 0")),
        "{seen:#?}"
    );
    assert!(
        seen.iter()
            .any(|text| text.contains("(optional)probe:optional failed! ")),
        "{seen:#?}"
    );
    // 汇总：一共 3 个，1 个必需的失败（`summary.failed`），1 个可选的失败。
    // Summary: 3 in all, 1 required failure (`summary.failed`), 1 optional failure.
    assert!(
        seen.iter()
            .any(|text| text.contains("commands.test.summary.failed")),
        "{seen:#?}"
    );
    assert!(
        seen.iter()
            .any(|text| text.contains("commands.test.summary.optional_failed")),
        "{seen:#?}"
    );
    assert!(!server.global().game_tests.active());

    // `runfailed` 只重跑上一轮失败的：可选的也算，`onlyRequiredTests` 时只剩必需的。
    // `runfailed` reruns only last run's failures: the optional one counts too, but only the
    // required one with `onlyRequiredTests`.
    let failed: Vec<&str> = server
        .global()
        .game_tests
        .failed
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(failed, ["probe:fails", "probe:optional"]);
    command(&mut server, &client, "test runfailed true");
    let seen = tick_until(&mut server, &client, "commands.test.summary");
    assert!(
        !seen.iter().any(|text| text.contains("probe:passes")),
        "{seen:#?}"
    );
    assert!(
        seen.iter()
            .any(|text| text.contains("probe:fails failed! ")),
        "{seen:#?}"
    );
    assert!(
        !seen.iter().any(|text| text.contains("probe:optional")),
        "{seen:#?}"
    );
    server.shut_down();
}

#[test]
fn an_unknown_selector_and_a_stop_follow_vanilla() {
    let dir = WorldDir::new("gametest-selector");
    pack(&dir);
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    let client = server.join_and_settle("Tester");
    player_mut(&mut server, client.id).permission_level = 4;
    client.take_frames();
    // `ResourceSelectorArgument.ERROR_NO_MATCHES`：模式和注册表 ID 两个参数。
    // `ResourceSelectorArgument.ERROR_NO_MATCHES`: the pattern and the registry id.
    command(&mut server, &client, "test run nothing:*");
    server.tick();
    let seen = messages(&client.take_frames());
    assert!(
        seen.iter()
            .any(|text| text.contains("argument.resource_selector.not_found")
                && text.contains("nothing:*")
                && text.contains("minecraft:test_instance")),
        "{seen:#?}"
    );
    // `/test stop` 停下正在跑的测试，不报告。
    // `/test stop` stops the running tests without a report.
    command(&mut server, &client, "test run probe:passes");
    server.tick();
    assert!(server.global().game_tests.active());
    command(&mut server, &client, "test stop");
    server.tick();
    assert!(!server.global().game_tests.active());
    for _ in 0..20 {
        server.tick();
    }
    let seen = messages(&client.take_frames());
    assert!(
        !seen.iter().any(|text| text.contains("passed!")),
        "{seen:#?}"
    );
    server.shut_down();
}

/// 环境照 `TestEnvironmentDefinition.activate` 按顺序生效，批次完了按 `List.reversed` 收尾：
/// 收尾函数先跑（这时难度还是困难），再恢复天气、游戏规则和难度。
///
/// Environments apply in order like `TestEnvironmentDefinition.activate` and are torn down
/// in reverse (`List.reversed`) after the batch: the teardown function runs first (the
/// difficulty is still hard), then weather, game rules and difficulty are restored.
#[test]
fn environments_apply_in_order_and_tear_down_in_reverse() {
    let dir = WorldDir::new("gametest-environment");
    pack(&dir);
    dir.write(
        "datapacks/probe/data/probe/test_environment/hard.json",
        r#"{"type": "minecraft:all_of", "definitions": [
            {"type": "minecraft:difficulty", "difficulty": "hard"},
            {"type": "minecraft:game_rules", "rules": {"minecraft:pvp": false}},
            {"type": "minecraft:weather", "weather": "thunder"},
            {"type": "minecraft:function", "setup": "probe:setup", "teardown": "probe:teardown"}
        ]}"#,
    );
    dir.write(
        "datapacks/probe/data/probe/function/setup.mcfunction",
        "scoreboard objectives add x dummy\n\
         execute store result score #setup_difficulty x run difficulty\n\
         execute store result score #setup_pvp x run gamerule minecraft:pvp\n",
    );
    dir.write(
        "datapacks/probe/data/probe/function/teardown.mcfunction",
        "execute store result score #teardown_difficulty x run difficulty\n",
    );
    dir.write(
        "datapacks/probe/data/probe/test_instance/hard.json",
        r#"{"type": "minecraft:function", "function": "minecraft:always_pass",
            "environment": "probe:hard", "structure": "minecraft:empty", "max_ticks": 5}"#,
    );
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    let client = server.join_and_settle("Tester");
    player_mut(&mut server, client.id).permission_level = 4;
    let difficulty = server.global().state().difficulty;
    assert_ne!(difficulty, crate::world_state::Difficulty::Hard);
    client.take_frames();

    command(&mut server, &client, "test run probe:hard");
    let seen = tick_until(&mut server, &client, "commands.test.summary");
    assert!(
        seen.iter().any(|text| text.contains("probe:hard passed!")),
        "{seen:#?}"
    );
    let score =
        |server: &Harness, holder: &str| server.global().scoreboard().score_value(holder, "x");
    // 设置函数跑在难度和规则之后。 / The setup function runs after difficulty and rules.
    assert_eq!(score(&server, "#setup_difficulty"), Some(3));
    assert_eq!(score(&server, "#setup_pvp"), Some(0));
    // 收尾函数最先跑：难度还没恢复。 / The teardown function runs first: still hard.
    assert_eq!(score(&server, "#teardown_difficulty"), Some(3));
    // 其余都恢复了；天气照 `resetWeatherCycle` + 晴天的 `apply`。
    // Everything else is restored; the weather by `resetWeatherCycle` + clear's `apply`.
    assert_eq!(server.global().state().difficulty, difficulty);
    assert!(
        server
            .global()
            .rules()
            .bool(mc_bamboo_data::gamerules::find("pvp").expect("pvp 规则"))
    );
    let weather = server.global().state().weather;
    assert!(!weather.raining && !weather.thundering);
    assert_eq!(weather.clear_time, 100_000);
    assert_eq!(weather.rain_time, 0);
    server.shut_down();
}

/// 测试实例方块界面上的「运行」照官方 `runTest`：告诉玩家开始了，就地跑这一个测试，
/// 结果照 `ReportGameListener` 广播；没有登记的测试时报 `error.no_test`。
///
/// The test instance block screen's "run" follows vanilla `runTest`: tell the player it
/// started, run this one test in place and broadcast the result like `ReportGameListener`;
/// without a registered test it reports `error.no_test`.
#[test]
fn the_block_screen_runs_its_test_in_place() {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_protocol::packet::play::{
        TestInstanceAction, TestInstanceBlockAction, TestInstanceData,
    };

    let dir = WorldDir::new("gametest_block");
    pack(&dir);
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    let client = server.join_and_settle("Tester");
    player_mut(&mut server, client.id).permission_level = 4;
    command(
        &mut server,
        &client,
        "setblock 0 -60 0 minecraft:test_instance_block",
    );
    server.tick();
    client.take_frames();
    let pos = BlockPos::new(0, -60, 0);
    let action = |test: Option<&str>| {
        PlayRequest::TestInstanceBlockAction(Box::new(TestInstanceBlockAction {
            pos,
            action: TestInstanceAction::Run,
            data: TestInstanceData {
                test: test.map(str::to_owned),
                size: [1, 1, 1],
                rotation: 0,
                ignore_entities: false,
                status: 0,
                error_message: None,
            },
        }))
    };

    server.request(&client, action(Some("probe:missing")));
    let seen = tick_until(&mut server, &client, "test_instance_block.error.no_test");
    assert!(
        !seen
            .iter()
            .any(|text| text.contains("test_instance_block.starting")),
        "{seen:#?}"
    );

    server.request(&client, action(Some("probe:passes")));
    let seen = tick_until(&mut server, &client, "probe:passes passed! (");
    let starting = position(&seen, "test_instance_block.starting");
    let passed = position(&seen, "probe:passes passed! (");
    assert!(starting < passed, "{seen:#?}");
    server.shut_down();
}

/// `/test create` 照官方 `createNewEmptyTest`：在来源附近放测试实例方块，结构框最底下一层铺
/// 基岩；`/test locate` 找到它，`/test clearall` 把框和方块清回空气。
///
/// `/test create` follows vanilla `createNewEmptyTest`: a test instance block near the source
/// with bedrock on the structure box's bottom layer; `/test locate` finds it and
/// `/test clearall` clears the box and the block back to air.
#[test]
fn create_locate_and_clear_follow_vanilla() {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks;

    let dir = WorldDir::new("gametest_create");
    pack(&dir);
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    let client = server.join_and_settle("Tester");
    player_mut(&mut server, client.id).permission_level = 4;
    client.take_frames();

    command(&mut server, &client, "test create probe:passes 3 2 4");
    let seen = tick_until(&mut server, &client, "commands.test.create.success");
    assert!(
        seen.iter().any(|text| text.contains("probe:passes")),
        "{seen:#?}"
    );
    let region = region_of(&mut server, client.id);
    let block = (-40..40)
        .flat_map(|x| (-40..40).flat_map(move |z| (-64..0).map(move |y| BlockPos::new(x, y, z))))
        .find(|&pos| region.chunks.block(pos) == Some(blocks::TEST_INSTANCE_BLOCK))
        .expect("放了测试实例方块");
    let base = block.offset(0, 1, 1);
    for x in 0..3 {
        for z in 0..4 {
            let floor = region.chunks.block(base.offset(x, 0, z));
            assert_eq!(floor, Some(blocks::BEDROCK), "{x} {z}");
            let above = region.chunks.block(base.offset(x, 1, z));
            assert_eq!(above, Some(blocks::AIR), "{x} {z}");
        }
    }
    assert_eq!(
        region
            .chunks
            .block(base.offset(3, 0, 0))
            .map(|s| s == blocks::BEDROCK),
        Some(false)
    );

    // 没登记的名字：选择器自己报 `not_found`（官方 `ResourceSelectorArgument`）。
    // An unregistered name: the selector itself reports `not_found` (vanilla
    // `ResourceSelectorArgument`).
    command(&mut server, &client, "test locate probe:made");
    let seen = tick_until(&mut server, &client, "argument.resource_selector.not_found");
    assert!(
        !seen
            .iter()
            .any(|text| text.contains("commands.test.locate.started")),
        "{seen:#?}"
    );

    command(&mut server, &client, "test locate probe:passes");
    let seen = tick_until(&mut server, &client, "commands.test.locate.done");
    assert!(
        seen.iter()
            .any(|text| text.contains("commands.test.locate.started")),
        "{seen:#?}"
    );
    assert!(
        seen.iter()
            .any(|text| text.contains("commands.test.locate.found")),
        "{seen:#?}"
    );

    command(&mut server, &client, "test clearall");
    let seen = tick_until(&mut server, &client, "commands.test.clear.success");
    assert!(!seen.is_empty());
    let region = region_of(&mut server, client.id);
    assert_eq!(region.chunks.block(block), Some(blocks::AIR));
    assert_eq!(region.chunks.block(base), Some(blocks::AIR));
    server.shut_down();
}

#[test]
fn gametest_batches_load_their_own_dimensions_and_report_to_the_source() {
    use mc_bamboo_core::{BlockPos, DimId};
    use mc_bamboo_world::chunk::HeightmapKind;

    let dir = WorldDir::new("gametest_dimensions");
    pack(&dir);
    for (name, dim) in [
        ("nether", "minecraft:the_nether"),
        ("end", "minecraft:the_end"),
        ("missing", "probe:missing"),
    ] {
        dir.write(
            &format!("datapacks/probe/data/probe/test_instance/dims_{name}.json"),
            &format!(
                r#"{{"type":"minecraft:function","function":"minecraft:always_pass",
                "environment":"minecraft:default","structure":"minecraft:empty",
                "dimension":"{dim}","max_ticks":5,"setup_ticks":2}}"#
            ),
        );
    }
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    let client = server.join_and_settle("Tester");
    let player = player_mut(&mut server, client.id);
    player.permission_level = 4;
    let base = BlockPos::containing(player.position());
    client.take_frames();

    command(&mut server, &client, "test run probe:dims_*");
    let mut seen = Vec::new();
    let mut found = [false; 2];
    for _ in 0..200 {
        server.tick();
        seen.extend(messages(&client.take_frames()));
        for island in server.world.islands.parked() {
            let region = &island.region;
            let Some(surface) =
                region
                    .chunks
                    .column_height(HeightmapKind::WorldSurface, base.x, base.z)
            else {
                continue;
            };
            let pos = BlockPos::new(base.x, surface, base.z + 3);
            if let Some(data) = crate::test_block_editor::get(region, pos) {
                let (index, name) = match region.dim {
                    DimId::Nether => (0, "probe:dims_nether"),
                    DimId::End => (1, "probe:dims_end"),
                    DimId::Overworld => panic!("测试不应放到来源维度"),
                };
                assert_eq!(data.test.as_deref(), Some(name));
                found[index] |= data.status == 2;
            }
        }
        if seen
            .iter()
            .any(|text| text.contains("commands.test.summary.all_required_passed"))
        {
            break;
        }
    }
    position(
        &seen,
        "Could not resolve level for dimension: probe:missing",
    );
    position(&seen, "probe:dims_nether passed!");
    position(&seen, "probe:dims_end passed!");
    position(&seen, "commands.test.summary.all_required_passed");
    assert_eq!(found, [true, true]);
    assert_eq!(
        seen.iter()
            .filter(|s| s.contains("commands.test.batch.starting"))
            .count(),
        2
    );
    assert!(!server.global().game_tests.active());
    for dim in DimId::ALL {
        assert!(server.global().forced_in(dim).is_empty());
    }
    server.shut_down();
}

#[test]
fn gametest_stop_and_in_place_runs_use_the_active_dimension() {
    use mc_bamboo_core::{BlockPos, DimId};
    use mc_bamboo_protocol::packet::play::TestInstanceData;

    let dir = WorldDir::new("gametest_in_place");
    pack(&dir);
    dir.write(
        "datapacks/probe/data/probe/test_instance/remote.json",
        r#"{"type":"minecraft:function","function":"minecraft:always_pass",
            "environment":{"type":"minecraft:difficulty","difficulty":"hard"},
            "structure":"minecraft:empty","dimension":"minecraft:the_end",
            "max_ticks":5,"setup_ticks":10}"#,
    );
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    let client = server.join_and_settle("Tester");
    player_mut(&mut server, client.id).permission_level = 4;
    let difficulty = server.global().state().difficulty;
    client.take_frames();

    command(&mut server, &client, "test run probe:remote");
    tick_until(&mut server, &client, "commands.test.batch.starting");
    assert_eq!(
        server.global().state().difficulty,
        crate::world_state::Difficulty::Hard
    );
    assert!(!server.global().forced_in(DimId::End).is_empty());
    command(&mut server, &client, "test stop");
    server.tick();
    assert!(!server.global().game_tests.active());
    assert!(server.global().forced_in(DimId::End).is_empty());
    assert_eq!(server.global().state().difficulty, difficulty);

    // 已有方块用 GlobalPos 所在的维度，即使定义指定了末地。
    // An existing block uses its GlobalPos dimension even if the definition specifies the End.
    command(
        &mut server,
        &client,
        "setblock 0 -60 0 minecraft:test_instance_block",
    );
    server.tick();
    client.take_frames();
    let pos = BlockPos::new(0, -60, 0);
    crate::test_block_editor::set(
        region_of(&mut server, client.id),
        pos,
        &TestInstanceData {
            test: Some("probe:remote".to_owned()),
            size: [1, 1, 1],
            rotation: 0,
            ignore_entities: false,
            status: 0,
            error_message: None,
        },
    );
    command(&mut server, &client, "test runclosest");
    tick_until(&mut server, &client, "probe:remote passed!");
    let block = crate::test_block_editor::get(region_of(&mut server, client.id), pos)
        .expect("原地测试方块");
    assert_eq!(block.status, 2);
    assert_eq!(server.global().state().difficulty, difficulty);
    server.shut_down();
}

#[test]
fn gametest_batch_completion_clears_all_forced_chunks_only_in_its_dimension() {
    use mc_bamboo_core::{ChunkPos, DimId};

    let dir = WorldDir::new("gametest_forced_chunks");
    pack(&dir);
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    let client = server.join_and_settle("Tester");
    player_mut(&mut server, client.id).permission_level = 4;
    client.take_frames();

    // 预先强制加载网格内外的区块，另一个维度在同一坐标的票要留下。
    // Force chunks inside and outside the grid, retaining the same coordinates in another dimension.
    let outside = ChunkPos::new(7, 9);
    for pos in [ChunkPos::new(0, 0), outside] {
        server.world.force_chunk_in(DimId::Overworld, pos, true);
    }
    server.world.force_chunk_in(DimId::Nether, outside, true);
    command(&mut server, &client, "test run probe:passes");
    tick_until(&mut server, &client, "commands.test.batch.starting");
    assert!(
        server
            .global()
            .forced_in(DimId::Overworld)
            .contains(&outside)
    );
    tick_until(&mut server, &client, "commands.test.summary");
    assert!(server.global().forced_in(DimId::Overworld).is_empty());
    assert!(server.global().forced_in(DimId::Nether).contains(&outside));

    server.world.force_chunk_in(DimId::Overworld, outside, true);
    command(&mut server, &client, "test run probe:fails");
    tick_until(&mut server, &client, "commands.test.summary.failed");
    assert!(server.global().forced_in(DimId::Overworld).is_empty());
    assert!(server.global().forced_in(DimId::Nether).contains(&outside));
    server.shut_down();
}

#[test]
fn gametest_timeline_attributes_replace_only_the_test_level_and_restore_on_stop() {
    use mc_bamboo_blocks::Level;
    use mc_bamboo_core::DimId;

    let dir = WorldDir::new("gametest_timelines");
    pack(&dir);
    dir.write(
        "datapacks/probe/data/probe/test_instance/layers.json",
        r#"{"type":"minecraft:function","function":"minecraft:always_pass",
            "environment":{"type":"minecraft:all_of","definitions":[
                {"type":"minecraft:clock_time","clock":"minecraft:overworld","time":114000},
                {"type":"minecraft:timeline_attributes","timelines":["minecraft:day","minecraft:day"]},
                {"type":"minecraft:timeline_attributes","timelines":["minecraft:day","minecraft:moon"]}
            ]},"structure":"minecraft:empty","dimension":"minecraft:the_end",
            "max_ticks":5,"setup_ticks":10}"#,
    );
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    let client = server.join_and_settle("Tester");
    player_mut(&mut server, client.id).permission_level = 4;
    client.take_frames();
    for stop in [true, false] {
        command(&mut server, &client, "test run probe:layers");
        tick_until(&mut server, &client, "commands.test.batch.starting");
        server.tick();
        let region = &mut server
            .world
            .islands
            .parked_mut()
            .find(|island| island.region.dim == DimId::End)
            .expect("末地测试岛")
            .region;
        let (level, _) = region.block_level();
        // 每个定义均从默认层开始。末地的默认天光为 15，单次 day 在午夜将它乘以 4/15。
        // Each definition rebuilds the defaults. One day layer multiplies the End's 15 by 4/15 at midnight.
        assert_eq!(level.sky_darken(), 11);
        assert_eq!(level.timelines().moon_brightness(level.clock_ticks()), 0.0);
        assert_eq!(level.eyeblossom_open(), Some(true));
        assert!(level.creaking_active());
        assert!(level.bees_stay_in_hive());
        assert!(!level.monsters_burn());
        assert_eq!(server.global().sky_darken_of(DimId::Nether), 11);
        assert!(server.global().game_tests.timelines[DimId::Overworld].is_none());
        if stop {
            command(&mut server, &client, "test stop");
            server.tick();
        } else {
            tick_until(
                &mut server,
                &client,
                "commands.test.summary.all_required_passed",
            );
        }
        let restored = server.global().view_for(DimId::End);
        assert!(!restored.timelines.has_day());
        assert_eq!(restored.timelines.moon_brightness(96_000), 1.0);
        assert_eq!(restored.sky_darken, 0);
    }
    server.shut_down();
}

/// 包里加的时钟和时间线也能当测试环境：`clock_time` 改包时钟并在收尾时改回，`timeline_attributes`
/// 把包时间线叠在测试维度的默认层和天气之后，按本世界的时间线表采样。
///
/// Clocks and timelines added by a pack work as test environments too: `clock_time` sets a pack
/// clock and restores it on teardown, and `timeline_attributes` layers a pack timeline over the
/// test dimension's default and weather layers, sampled from this world's timeline table.
#[test]
fn gametest_environments_use_pack_clocks_and_pack_timelines() {
    use mc_bamboo_blocks::Level;
    use mc_bamboo_core::DimId;

    let dir = WorldDir::new("gametest_pack_timelines");
    pack(&dir);
    dir.write("datapacks/probe/data/probe/world_clock/noon.json", "{}");
    dir.write(
        "datapacks/probe/data/probe/timeline/tide.json",
        r#"{"clock":"probe:noon","tracks":{
            "gameplay/monsters_burn":{"keyframes":[{"ticks":0,"value":false},{"ticks":6000,"value":true}]},
            "gameplay/sky_light_level":{"modifier":"multiply","keyframes":[{"ticks":0,"value":0.5}]}}}"#,
    );
    dir.write(
        "datapacks/probe/data/probe/test_environment/tide.json",
        r#"{"type":"minecraft:all_of","definitions":[
            {"type":"minecraft:clock_time","clock":"probe:noon","time":6000},
            {"type":"minecraft:timeline_attributes","timelines":["probe:tide"]}]}"#,
    );
    dir.write(
        "datapacks/probe/data/probe/test_instance/tide.json",
        r#"{"type":"minecraft:function","function":"minecraft:always_pass","environment":"probe:tide",
            "structure":"minecraft:empty","dimension":"minecraft:the_end","max_ticks":5,"setup_ticks":10}"#,
    );
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    let client = server.join_and_settle("Tester");
    player_mut(&mut server, client.id).permission_level = 4;
    client.take_frames();
    let noon = |server: &Harness| {
        server
            .global()
            .clock_named("probe:noon")
            .unwrap()
            .total_ticks
    };
    let before = noon(&server);
    assert!(before < 6000);
    assert_eq!(server.global().view_for(DimId::End).sky_darken, 0);

    command(&mut server, &client, "test run probe:tide");
    tick_until(&mut server, &client, "commands.test.batch.starting");
    server.tick();
    assert!((6000..6100).contains(&noon(&server)));
    let region = &mut server
        .world
        .islands
        .parked_mut()
        .find(|island| island.region.dim == DimId::End)
        .expect("末地测试岛")
        .region;
    // 岛在自己的刻里绑着这一刻的时钟页；这里在刻外读，照样绑上。
    // An island binds this tick's clock page while it ticks; bind it for this read outside a tick.
    let view = region.global.clone();
    let bound = view.bind_data();
    let (level, _) = region.block_level();
    // 末地的天光 15 乘包时间线的 0.5；怪物燃烧在包时钟走到 6000 以后才是真。
    // The End's sky light 15 times the pack timeline's 0.5; monsters burn only once the pack
    // clock has reached 6000.
    assert_eq!(level.sky_darken(), 7);
    assert!(level.monsters_burn());
    drop(bound);
    assert!(server.global().game_tests.timelines[DimId::Overworld].is_none());
    assert!(
        !server
            .global()
            .view_for(DimId::Overworld)
            .timelines
            .monsters_burn_in(
                mc_bamboo_data::dimension::DimensionFacts::of(DimId::Overworld),
                18_000
            )
    );

    tick_until(
        &mut server,
        &client,
        "commands.test.summary.all_required_passed",
    );
    assert!(noon(&server) < 6000);
    let restored = server.global().view_for(DimId::End);
    assert_eq!(restored.sky_darken, 0);
    server.shut_down();
}
