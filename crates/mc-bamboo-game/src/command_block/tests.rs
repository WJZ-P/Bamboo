//! 命令方块在游戏层跑起来：通电、连锁、条件、自动、循环、长度上限、输出、存盘。
//!
//! Command blocks running in the game layer: power, chains, conditions, automatic,
//! repeating, the length limit, output and saving.

use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::blocks;
use mc_bamboo_protocol::packet::play::CommandBlockMode;
use mc_bamboo_world::flat;

use super::{CommandBlockData, CommandBlockEdit, on_set};
use crate::{
    command::test_support::Scene,
    global_port::{GlobalEffect, GlobalPort},
};

/// 超平坦地面上第一层空气，和命令里写的 `-60` 一致。
///
/// The first air layer above the superflat ground, the `-60` written in the commands.
const Y: i32 = flat::surface_y();

const fn at(x: i32, z: i32) -> BlockPos {
    BlockPos::new(x, Y, z)
}

/// 一名 OP（权限 2，创造模式）和一个 `result` 计分项，`#total` 从 0 起。
///
/// One operator (level 2, creative) and a `result` objective with `#total` at 0.
fn scene() -> Scene {
    let mut scene = Scene::new(&[("Op", 2)]);
    scene.run("scoreboard objectives add result dummy");
    scene.run("scoreboard players set #total result 0");
    scene
}

/// 用编辑界面的包写一个命令方块（`handleSetCommandBlock`），方块已经用 `/setblock` 放好。
///
/// Write a command block through the editor packet (`handleSetCommandBlock`); the block was
/// placed with `/setblock` first.
fn edit(scene: &mut Scene, pos: BlockPos, command: &str, mode: CommandBlockMode, automatic: bool) {
    edit_with(scene, pos, command, mode, false, automatic);
}

fn edit_with(
    scene: &mut Scene,
    pos: BlockPos,
    command: &str,
    mode: CommandBlockMode,
    conditional: bool,
    automatic: bool,
) {
    let id = scene.id(0);
    on_set(
        &mut scene.region,
        id,
        CommandBlockEdit {
            pos,
            command: command.to_owned(),
            mode,
            track_output: true,
            conditional,
            automatic,
        },
    );
    scene.region.links.flush();
}

/// 一个游戏刻的计划刻阶段，直接端口（单岛、精确模式）。
///
/// One game tick's scheduled-tick phase under the direct port (one island, exact mode).
fn tick(scene: &mut Scene) {
    scene.region.advance_tick();
    let mut port = GlobalPort::Direct(&mut scene.global);
    crate::interaction::run_block_ticks(&mut port, &mut scene.region);
}

fn ticks(scene: &mut Scene, count: usize) {
    for _ in 0..count {
        tick(scene);
    }
}

fn total(scene: &mut Scene) -> i32 {
    scene
        .run("scoreboard players get #total result")
        .1
        .expect("#total has a score")
}

fn record(scene: &Scene, pos: BlockPos) -> &CommandBlockData {
    scene
        .region
        .command_blocks
        .get(&pos)
        .expect("the command block has a record")
}

fn block(scene: &Scene, pos: BlockPos) -> u32 {
    scene.region.chunks.block(pos).expect("loaded")
}

/// `LastOutput` 去掉 `[HH:mm:ss] ` 前缀后的短文本。
///
/// `LastOutput` as a short string without the `[HH:mm:ss] ` prefix.
fn last_output(scene: &Scene, pos: BlockPos) -> Option<String> {
    let output = record(scene, pos).last_output.as_ref()?;
    let text = crate::command::test_support::describe(output.tag());
    Some(text.get(11..).unwrap_or_default().to_owned())
}

#[test]
fn a_redstone_block_fires_an_impulse_block_once_on_the_rising_edge() {
    let mut scene = scene();
    let command = at(2, 2);
    scene.run("setblock 2 -60 2 command_block[facing=east]");
    edit(
        &mut scene,
        command,
        "setblock 4 -60 6 stone",
        CommandBlockMode::Redstone,
        false,
    );
    tick(&mut scene);
    assert_eq!(
        block(&scene, at(4, 6)),
        blocks::AIR,
        "nothing runs unpowered"
    );

    scene.run("setblock 1 -60 2 redstone_block");
    assert!(record(&scene, command).powered, "neighborChanged powers it");
    assert_eq!(
        block(&scene, at(4, 6)),
        blocks::AIR,
        "the command waits for the tick"
    );
    tick(&mut scene);
    assert_eq!(block(&scene, at(4, 6)), blocks::STONE);
    assert_eq!(record(&scene, command).success_count, 1);
    assert_eq!(
        last_output(&scene, command).as_deref(),
        Some("commands.setblock.success(4, -60, 6)")
    );
    let ran_at = record(&scene, command).last_execution;
    assert_eq!(ran_at, scene.region.tick.game_time());

    // 一直通电不会再跑：只有上升沿排刻。
    // Staying powered does not run it again: only the rising edge schedules a tick.
    scene.run("setblock 4 -60 6 air");
    ticks(&mut scene, 3);
    assert_eq!(block(&scene, at(4, 6)), blocks::AIR);
    assert_eq!(record(&scene, command).last_execution, ran_at);

    // 断电再通电又跑一次。
    // Power off and on again runs it once more.
    scene.run("setblock 1 -60 2 air");
    assert!(!record(&scene, command).powered);
    scene.run("setblock 1 -60 2 redstone_block");
    tick(&mut scene);
    assert_eq!(block(&scene, at(4, 6)), blocks::STONE);
}

/// 三格连锁，中间是条件型：前一格成功时整条都跑，失败时中间那格 `SuccessCount` 清零、
/// 不跑，后面那格照跑。
///
/// A three-block chain whose middle block is conditional: with the first succeeding all
/// three run; with it failing the middle one gets `SuccessCount` 0 and does not run, and the
/// last one still runs.
#[test]
fn a_conditional_chain_block_follows_the_block_behind_it() {
    for (first, expected_total, expected_counts) in [
        ("scoreboard players add #total result 1", 111, [1, 1, 1]),
        ("scoreboard players get #missing result", 100, [0, 0, 1]),
    ] {
        let mut scene = scene();
        scene.run("setblock 2 -60 2 command_block[facing=east]");
        scene.run("setblock 3 -60 2 chain_command_block[facing=east,conditional=true]");
        scene.run("setblock 4 -60 2 chain_command_block[facing=east]");
        edit(
            &mut scene,
            at(2, 2),
            first,
            CommandBlockMode::Redstone,
            false,
        );
        edit_with(
            &mut scene,
            at(3, 2),
            "scoreboard players add #total result 10",
            CommandBlockMode::Sequence,
            true,
            true,
        );
        edit(
            &mut scene,
            at(4, 2),
            "scoreboard players add #total result 100",
            CommandBlockMode::Sequence,
            true,
        );
        scene.run("setblock 1 -60 2 redstone_block");
        tick(&mut scene);
        assert_eq!(total(&mut scene), expected_total, "{first}");
        let counts = [at(2, 2), at(3, 2), at(4, 2)].map(|pos| record(&scene, pos).success_count);
        assert_eq!(counts, expected_counts, "{first}");
        assert_eq!(
            record(&scene, at(3, 2)).condition_met,
            expected_counts[0] > 0,
            "{first}"
        );
    }
}

/// 通电的循环型命令方块每刻跑一次；同一刻里连锁绕回来碰到已经跑过的那一格就停。
///
/// A powered repeating block runs once per tick; a chain looping back to a block that
/// already ran this tick stops there.
#[test]
fn a_repeating_block_runs_every_tick_and_a_looping_chain_runs_each_block_once() {
    let mut scene = scene();
    scene.run("setblock 2 -60 2 repeating_command_block[facing=east]");
    edit(
        &mut scene,
        at(2, 2),
        "scoreboard players add #total result 1",
        CommandBlockMode::Auto,
        false,
    );
    scene.run("setblock 1 -60 2 redstone_block");
    ticks(&mut scene, 5);
    assert_eq!(total(&mut scene), 5);
    scene.run("setblock 1 -60 2 air");
    ticks(&mut scene, 3);
    assert_eq!(
        total(&mut scene),
        6,
        "the tick already scheduled still runs"
    );

    // 3,6 → 3,7 → 4,7 → 4,6 → 回到 3,6。
    // 3,6 → 3,7 → 4,7 → 4,6 → back to 3,6.
    let mut scene = self::scene();
    scene.run("setblock 2 -60 6 command_block[facing=east]");
    scene.run("setblock 3 -60 6 chain_command_block[facing=south]");
    scene.run("setblock 3 -60 7 chain_command_block[facing=east]");
    scene.run("setblock 4 -60 7 chain_command_block[facing=north]");
    scene.run("setblock 4 -60 6 chain_command_block[facing=west]");
    edit(&mut scene, at(2, 6), "", CommandBlockMode::Redstone, false);
    for (pos, add) in [
        (at(3, 6), 1),
        (at(3, 7), 10),
        (at(4, 7), 100),
        (at(4, 6), 1000),
    ] {
        edit(
            &mut scene,
            pos,
            &format!("scoreboard players add #total result {add}"),
            CommandBlockMode::Sequence,
            true,
        );
    }
    scene.run("setblock 1 -60 6 redstone_block");
    tick(&mut scene);
    assert_eq!(total(&mut scene), 1111);
    assert_eq!(
        record(&scene, at(2, 6)).success_count,
        0,
        "no command sets SuccessCount to 0"
    );
}

/// 自动的循环型命令方块不用红石：编辑时 `setAutomatic` 就排了第一刻。
///
/// An automatic repeating block needs no redstone: `setAutomatic` in the editor schedules the
/// first tick.
#[test]
fn an_automatic_repeating_block_runs_without_power() {
    let mut scene = scene();
    scene.run("setblock 2 -60 2 repeating_command_block[facing=east]");
    edit(
        &mut scene,
        at(2, 2),
        "scoreboard players add #total result 1",
        CommandBlockMode::Auto,
        true,
    );
    ticks(&mut scene, 4);
    assert_eq!(total(&mut scene), 4);
    edit(
        &mut scene,
        at(2, 2),
        "scoreboard players add #total result 1",
        CommandBlockMode::Auto,
        false,
    );
    ticks(&mut scene, 3);
    assert_eq!(
        total(&mut scene),
        5,
        "the last scheduled tick runs once more"
    );
}

/// `max_command_sequence_length` 限住连锁的格数。
///
/// `max_command_sequence_length` limits the number of chain steps.
#[test]
fn a_chain_stops_at_the_length_limit() {
    let mut scene = scene();
    scene.run("gamerule max_command_sequence_length 2");
    scene.run("setblock 2 -60 2 command_block[facing=east]");
    edit(
        &mut scene,
        at(2, 2),
        "scoreboard players add #total result 1",
        CommandBlockMode::Redstone,
        false,
    );
    for x in 3..=5 {
        scene.run(&format!(
            "setblock {x} -60 2 chain_command_block[facing=east]"
        ));
        edit(
            &mut scene,
            at(x, 2),
            "scoreboard players add #total result 1",
            CommandBlockMode::Sequence,
            true,
        );
    }
    scene.run("setblock 1 -60 2 redstone_block");
    tick(&mut scene);
    assert_eq!(total(&mut scene), 3);
    assert_eq!(record(&scene, at(5, 2)).last_execution, -1);
}

/// 命令失败时 `SuccessCount` 是 0，比较器读到 0；成功时读到成功的分支数。
///
/// A failing command leaves `SuccessCount` at 0 and the comparator reads 0; a success reads
/// the number of successful branches.
#[test]
fn the_comparator_reads_the_success_count() {
    let mut scene = scene();
    scene.run("summon cow 8 -60 8");
    scene.run("summon cow 9 -60 8");
    scene.run("setblock 2 -60 2 command_block[facing=east]");
    scene.run("setblock 1 -60 2 comparator[facing=east]");
    edit(
        &mut scene,
        at(2, 2),
        "execute as @e[type=cow] run scoreboard players add #total result 1",
        CommandBlockMode::Redstone,
        false,
    );
    scene.run("setblock 2 -60 1 redstone_block");
    ticks(&mut scene, 4);
    assert_eq!(record(&scene, at(2, 2)).success_count, 2);
    assert_eq!(scene.region.redstone.comparator_output(at(1, 2)), 2);

    edit(
        &mut scene,
        at(2, 2),
        "scoreboard players get #missing result",
        CommandBlockMode::Redstone,
        false,
    );
    ticks(&mut scene, 4);
    assert_eq!(
        scene.region.redstone.comparator_output(at(1, 2)),
        0,
        "editing resets SuccessCount and setChanged updates the comparator"
    );
    scene.run("setblock 2 -60 1 air");
    scene.run("setblock 2 -60 1 redstone_block");
    ticks(&mut scene, 4);
    assert_eq!(record(&scene, at(2, 2)).success_count, 0);
    assert!(
        last_output(&scene, at(2, 2))
            .is_some_and(|text| text.starts_with("commands.scoreboard.players.get.null")),
        "{:?}",
        last_output(&scene, at(2, 2))
    );
    assert_eq!(scene.region.redstone.comparator_output(at(1, 2)), 0);
}

/// `commandBlockOutput` 为真时其他 OP 收到灰色的 `chat.type.admin`；`TrackOutput` 为假或规则
/// 关掉时没有，`LastOutput` 也只在跟踪输出时写。
///
/// With `commandBlockOutput` other ops receive the grey `chat.type.admin`; not with
/// `TrackOutput` off or the rule off, and `LastOutput` is only written while tracking.
#[test]
fn command_block_output_reaches_ops_only_when_tracked_and_allowed() {
    let mut scene = Scene::new(&[("Op", 2), ("Guest", 0)]);
    scene.run("setblock 2 -60 2 command_block[facing=east]");
    let fire = |scene: &mut Scene| {
        scene.run("setblock 1 -60 2 air");
        scene.run("setblock 1 -60 2 redstone_block");
        tick(scene);
        scene.region.links.flush();
        let system_chat = <mc_bamboo_protocol::packet::play::SystemChat<'_> as
            mc_bamboo_protocol::packet::ClientboundPacket>::ID;
        scene.players[0]
            .1
            .take_frames()
            .into_iter()
            .filter(|(id, _)| *id == system_chat)
            .map(|(_, body)| {
                let mut nbt =
                    mc_bamboo_nbt::Reader::new(&body, mc_bamboo_nbt::Accounter::unlimited());
                crate::command::test_support::describe(&nbt.tag().expect("chat tag"))
            })
            .collect::<Vec<String>>()
    };
    edit(
        &mut scene,
        at(2, 2),
        "setblock 4 -60 6 stone",
        CommandBlockMode::Redstone,
        false,
    );
    for (_, sink) in &scene.players {
        sink.take_frames();
    }
    assert_eq!(
        fire(&mut scene),
        vec!["chat.type.admin(@, commands.setblock.success(4, -60, 6))".to_owned()]
    );

    scene.run("gamerule command_block_output false");
    scene.run("setblock 4 -60 6 air");
    assert!(fire(&mut scene).is_empty(), "the rule is off");
    scene.run("gamerule command_block_output true");

    let id = scene.id(0);
    on_set(
        &mut scene.region,
        id,
        CommandBlockEdit {
            pos: at(2, 2),
            command: "setblock 4 -60 6 dirt".to_owned(),
            mode: CommandBlockMode::Redstone,
            track_output: false,
            conditional: false,
            automatic: false,
        },
    );
    for (_, sink) in &scene.players {
        sink.take_frames();
    }
    assert!(
        fire(&mut scene).is_empty(),
        "the block does not track output"
    );
    assert_eq!(block(&scene, at(4, 6)), blocks::DIRT);
    assert_eq!(record(&scene, at(2, 2)).last_output, None);
}

/// `Searge` 不跑命令，`LastOutput` 是 `#itzlipofutzli`，`SuccessCount` 是 1；Java 的
/// `equalsIgnoreCase` 也认 `ſearge`。
///
/// `Searge` runs nothing, sets `LastOutput` to `#itzlipofutzli` and `SuccessCount` to 1;
/// Java's `equalsIgnoreCase` also accepts `ſearge`.
#[test]
fn searge_is_an_easter_egg() {
    assert!(crate::base_command_block::is_searge("sEARGE"));
    assert!(crate::base_command_block::is_searge("ſearge"));
    assert!(!crate::base_command_block::is_searge("Searg"));
    assert!(!crate::base_command_block::is_searge("Searges"));
    let mut scene = scene();
    scene.run("setblock 2 -60 2 command_block[facing=east]");
    edit(
        &mut scene,
        at(2, 2),
        "searge",
        CommandBlockMode::Redstone,
        false,
    );
    scene.run("setblock 1 -60 2 redstone_block");
    tick(&mut scene);
    let record = record(&scene, at(2, 2));
    assert_eq!(record.success_count, 1);
    assert_eq!(
        record.last_execution, -1,
        "the easter egg skips lastExecution"
    );
    assert_eq!(
        record
            .last_output
            .as_ref()
            .map(|output| output.tag().clone()),
        Some(
            mc_bamboo_protocol::text::Component::text("#itzlipofutzli")
                .tag()
                .clone()
        )
    );
}

/// 编辑命令方块（`setCommand` 里的 `setChanged`）要标脏区块，不然只改命令时存不进盘。
///
/// Editing a command block (the `setChanged` inside `setCommand`) marks the chunk dirty, or a
/// command-only edit would never reach the disk.
#[test]
fn editing_a_command_block_marks_its_chunk_dirty() {
    let mut scene = scene();
    scene.run("setblock 2 -60 2 command_block[facing=east]");
    scene.region.dirty.take();
    edit(
        &mut scene,
        at(2, 2),
        "say hi",
        CommandBlockMode::Redstone,
        false,
    );
    assert!(scene.region.dirty.pending_contains(ChunkPos::new(0, 0)));
}

/// `/setblock` 把一种命令方块换成另一种时官方新建空的方块实体；编辑界面换种类时把旧的放回去。
///
/// `/setblock` turning one command block into another gives a fresh, empty block entity; the
/// editor switching kinds puts the old one back.
#[test]
fn replacing_the_kind_keeps_the_entity_only_through_the_editor() {
    let mut scene = scene();
    scene.run("setblock 2 -60 2 command_block[facing=east]");
    edit(
        &mut scene,
        at(2, 2),
        "say hi",
        CommandBlockMode::Redstone,
        false,
    );
    edit(
        &mut scene,
        at(2, 2),
        "say hi",
        CommandBlockMode::Auto,
        false,
    );
    assert!(
        mc_bamboo_blocks::BlockState(block(&scene, at(2, 2))).is(blocks::REPEATING_COMMAND_BLOCK)
    );
    assert_eq!(record(&scene, at(2, 2)).command, "say hi");

    scene.run("setblock 2 -60 2 chain_command_block[facing=east]");
    assert!(
        scene.region.command_blocks.get(&at(2, 2)).is_none(),
        "the old entity is gone"
    );
    scene.run("setblock 2 -60 2 chain_command_block[facing=up]");
    edit(
        &mut scene,
        at(2, 2),
        "say up",
        CommandBlockMode::Sequence,
        false,
    );
    scene.run("setblock 2 -60 2 chain_command_block[facing=down]");
    assert_eq!(
        record(&scene, at(2, 2)).command,
        "say up",
        "a state change of the same block keeps the entity"
    );
}

/// 存盘读盘后命令、`SuccessCount`、`LastOutput`、`LastExecution` 和三个布尔都还在。
///
/// The command, `SuccessCount`, `LastOutput`, `LastExecution` and the three booleans survive
/// a save and load.
#[test]
fn command_block_state_survives_a_save_and_load() {
    use crate::region::chunk_content::{decode, encode};

    let mut scene = scene();
    scene.run("setblock 2 -60 2 repeating_command_block[facing=east]");
    edit(
        &mut scene,
        at(2, 2),
        "scoreboard players add #total result 1",
        CommandBlockMode::Auto,
        true,
    );
    scene.run("setblock 1 -60 2 redstone_block");
    ticks(&mut scene, 2);
    let mut before = record(&scene, at(2, 2)).clone();
    assert!(before.powered && before.automatic && before.condition_met);
    assert_eq!(before.success_count, 1);
    assert!(before.last_output.is_some());
    assert!(before.last_execution > 0);

    scene.region.chunks.finish_light_updates();
    let columns = scene
        .region
        .take_columns(&[ChunkPos::new(0, 0)].into_iter().collect())
        .expect("the chunk can move");
    let column = columns.get(&ChunkPos::new(0, 0)).expect("taken");
    let encoded = encode(column, ChunkPos::new(0, 0)).expect("encodes");
    let decoded = decode(
        ChunkPos::new(0, 0),
        &encoded.chunk,
        encoded.entities.as_ref(),
    )
    .expect("decodes");
    assert!(decoded.problems.is_empty(), "{:?}", decoded.problems);
    let after = decoded
        .column
        .command_blocks()
        .get(&at(2, 2))
        .expect("the record is back");
    // 读盘按官方文本 `Codec` 规范化，比规范化以后的样子。
    // Loading normalises through the official text codec; compare the normalised form.
    before.last_output = before.last_output.as_ref().map(|output| {
        mc_bamboo_protocol::components::text::checked_component(output.tag())
            .expect("the output passes the codec")
    });
    assert_eq!(*after, before);
}

/// 多岛的排队端口下，岛先算出加时成功，命令连同来源交给主控。
/// The island previews the time change and queues the command with its source.
#[test]
fn a_global_command_is_queued_under_the_queued_port() {
    let mut scene = scene();
    scene.run("setblock 2 -60 2 command_block[facing=east]");
    edit(
        &mut scene,
        at(2, 2),
        "time add 100",
        CommandBlockMode::Redstone,
        false,
    );
    scene.run("setblock 1 -60 2 redstone_block");
    scene.region.advance_tick();
    let mut effects = Vec::new();
    crate::interaction::run_block_ticks(&mut GlobalPort::Queued(&mut effects), &mut scene.region);
    assert_eq!(record(&scene, at(2, 2)).success_count, 1);
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, GlobalEffect::Deferred { .. })),
        "the command waits for the master"
    );
}

#[test]
fn queued_output_follows_the_block_even_when_the_source_moves() {
    for (command, expected, key) in [
        (
            "execute positioned 9 -60 9 run difficulty hard",
            1,
            "commands.difficulty.success",
        ),
        ("difficulty easy", 0, "commands.difficulty.failure"),
        (
            "scoreboard players add #total result 1",
            1,
            "commands.scoreboard.players.add.success.single",
        ),
    ] {
        let mut scene = scene();
        let pos = at(2, 2);
        scene.run("setblock 2 -60 2 command_block[facing=east]");
        edit(&mut scene, pos, command, CommandBlockMode::Redstone, false);
        scene.run("setblock 1 -60 2 redstone_block");
        scene.region.links.flush();
        scene.players[0].1.take_frames();
        scene.region.advance_tick();
        let mut effects = Vec::new();
        crate::interaction::run_block_ticks(
            &mut GlobalPort::Queued(&mut effects),
            &mut scene.region,
        );
        assert_eq!(record(&scene, pos).success_count, expected, "{command}");
        assert!(
            last_output(&scene, pos).is_some_and(|text| text.contains(key)),
            "{command}"
        );
        let mut rest = Vec::new();
        let effects = effects
            .into_iter()
            .filter_map(|e| crate::global_port::FunctionWrite::take(e, &mut rest, false))
            .map(crate::global_port::FunctionWrite::into_effect)
            .collect();
        crate::global_port::apply_all(
            &mut scene.global,
            &mut crate::command::CommandWorld::single(&mut scene.region),
            effects,
        );
        assert_eq!(record(&scene, pos).success_count, expected, "{command}");
        scene.region.links.flush();
        let system_chat = <mc_bamboo_protocol::packet::play::SystemChat<'_> as
            mc_bamboo_protocol::packet::ClientboundPacket>::ID;
        let messages = scene.players[0]
            .1
            .take_frames()
            .into_iter()
            .filter(|(id, _)| *id == system_chat)
            .count();
        assert_eq!(messages, expected as usize, "{command}");
        let actual = last_output(&scene, pos);
        assert!(
            actual.as_ref().is_some_and(|s| s.contains(key)),
            "{command}: {actual:?}"
        );
    }
}

#[test]
fn queued_output_does_not_overwrite_a_later_edit() {
    for command in ["difficulty easy", "bossbar remove missing"] {
        let mut scene = scene();
        let pos = at(2, 2);
        scene.run("setblock 2 -60 2 command_block[facing=east]");
        edit(&mut scene, pos, command, CommandBlockMode::Redstone, false);
        scene.run("setblock 1 -60 2 redstone_block");
        scene.region.advance_tick();
        let mut effects = Vec::new();
        crate::interaction::run_block_ticks(
            &mut GlobalPort::Queued(&mut effects),
            &mut scene.region,
        );
        let before = last_output(&scene, pos);
        if command == "difficulty easy" {
            assert!(
                before
                    .as_ref()
                    .is_some_and(|text| text.contains("commands.difficulty.failure"))
            );
            scene
                .global
                .set_difficulty(crate::world_state::Difficulty::Hard);
        } else {
            assert_eq!(before, None);
        }
        edit(
            &mut scene,
            pos,
            "say next",
            CommandBlockMode::Redstone,
            false,
        );
        crate::global_port::apply_all(
            &mut scene.global,
            &mut crate::command::CommandWorld::single(&mut scene.region),
            effects,
        );
        assert_eq!(record(&scene, pos).success_count, 0);
        assert_eq!(last_output(&scene, pos), before);
    }
}

/// 同一刻里命令方块的改动后面的计划刻看得到：两个命令方块同一刻到期，前一个把后一个
/// 拆了，后一个就不跑。
///
/// Later scheduled ticks of the same game tick see a command block's changes: two command
/// blocks are due together and the first removes the second, which then never runs.
#[test]
fn a_command_runs_before_later_ticks_of_the_same_game_tick() {
    let mut scene = scene();
    scene.run("setblock 2 -60 2 command_block[facing=east]");
    scene.run("setblock 2 -60 4 command_block[facing=east]");
    edit(
        &mut scene,
        at(2, 2),
        "setblock 2 -60 4 air",
        CommandBlockMode::Redstone,
        false,
    );
    edit(
        &mut scene,
        at(2, 4),
        "scoreboard players add #total result 1",
        CommandBlockMode::Redstone,
        false,
    );
    // 2,3 的红石块同时挨着两个：先北边那个排刻。
    // The redstone block at 2,3 touches both; the north one schedules first.
    scene.run("setblock 2 -60 3 redstone_block");
    tick(&mut scene);
    assert_eq!(block(&scene, at(2, 4)), blocks::AIR);
    assert_eq!(total(&mut scene), 0);
}

/// 计划刻阶段改前改后的耗时：改前是原来的整段驱动（`run_due_ticks`），改后是逐段驱动
/// （`interaction::run_block_ticks`）。两个一模一样的场景各用一条驱动齐步走，每刻各自计时。
///
/// - 侦测器：64×64 对，奇数刻约 8192 条方块计划刻，偶数刻没有；按奇偶取中位数。
/// - 水：400 个水源每 32 刻放下 / 拿走一次，水一直在铺开或退回，流体计划刻为主。
/// - 命令方块：两边都是改后的驱动，一边多一个每刻都到期的自动循环命令方块，看到期列表里
///   有命令方块时多花多少（含这条命令本身）。
///
/// 跑法：`cargo test --release -p mc-bamboo-game --lib command_block::tests::scheduled_tick_benchmark -- --ignored --nocapture`
///
/// The scheduled-tick phase before and after: before is the original single-pass driver
/// (`run_due_ticks`), after is the segmented driver (`interaction::run_block_ticks`). Two
/// identical scenes, one driver each, advance in lockstep and each tick is timed: observers
/// (about 8192 block ticks on odd ticks), water toggled every 32 ticks (fluid ticks), and the
/// segmented driver with and without a command block due every tick.
#[test]
#[ignore = "benchmark, run in release with --ignored --nocapture"]
fn scheduled_tick_benchmark() {
    use std::time::{Duration, Instant};

    use mc_bamboo_blocks::{BlockState, World, state::FACING};
    use mc_bamboo_core::Direction;

    const SOURCES: i32 = 20;

    /// 64×64 对互相盯着的侦测器：奇数刻约 8192 条方块计划刻，偶数刻没有。
    /// 64×64 pairs of observers watching each other: about 8192 block ticks on odd ticks.
    fn observers(with_command_block: bool) -> Scene {
        let mut scene = scene();
        if with_command_block {
            scene.run("setblock 2 -60 2 repeating_command_block[facing=east]");
            edit(
                &mut scene,
                at(2, 2),
                "scoreboard players add #total result 1",
                CommandBlockMode::Auto,
                true,
            );
        }
        let region = &mut scene.region;
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        let observer = |facing| BlockState(blocks::OBSERVER).with(FACING, facing);
        for row in 0..64 {
            for pair in 0..64 {
                let west = BlockPos::new(16 + pair * 3, Y, 16 + row * 2);
                world.set_block(west, observer(Direction::East), 3);
                world.set_block(west.east(), observer(Direction::West), 3);
            }
        }
        drop(world);
        scene
    }

    /// 400 个水源全放下或全拿走（不计时）。
    /// Place or remove all 400 water sources (untimed).
    fn toggle_water(scene: &mut Scene, place: bool) {
        let region = &mut scene.region;
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        let state = BlockState(if place { blocks::WATER } else { blocks::AIR });
        for row in 0..SOURCES {
            for column in 0..SOURCES {
                world.set_block(BlockPos::new(16 + column * 17, Y, 16 + row * 17), state, 3);
            }
        }
    }

    fn original(scene: &mut Scene) {
        let region = &mut scene.region;
        region.advance_tick();
        let now = region.tick.game_time();
        let (mut level, ticks) = region.block_level();
        let outcome = mc_bamboo_blocks::run_due_ticks(&mut level, ticks, now);
        crate::interaction::send_effects(region, None, &outcome.effects);
    }

    fn segmented(scene: &mut Scene) {
        tick(scene);
    }

    fn timed(run: fn(&mut Scene), scene: &mut Scene) -> Duration {
        let start = Instant::now();
        run(scene);
        start.elapsed()
    }

    fn median(samples: &mut [Duration]) -> Duration {
        samples.sort();
        samples[samples.len() / 2]
    }

    fn change(after: Duration, before: Duration) -> String {
        format!(
            "{:+.2}%",
            (after.as_secs_f64() / before.as_secs_f64() - 1.0) * 100.0
        )
    }

    /// 两个一模一样的场景各用一条驱动，逐刻齐步走（每刻两边都跑一次，谁先跑每刻轮换），
    /// 每刻两边各自计时：两边每刻的活一样多，机器忙闲的漂移两边一起吃。
    /// 返回 [边][这一刻是第几刻 % 2] 的样本。
    ///
    /// Two identical scenes, one driver each, advanced in lockstep (both run every tick and the
    /// one going first alternates); each side is timed every tick, so both do the same work per
    /// tick and drift in machine load hits both. Returns samples by [side][tick % 2].
    type Side = (Scene, fn(&mut Scene));

    fn lockstep(
        mut sides: [Side; 2],
        warmup: usize,
        measured: usize,
        mut between: impl FnMut(usize, &mut Scene),
    ) -> ([[Vec<Duration>; 2]; 2], [Scene; 2]) {
        let mut samples: [[Vec<Duration>; 2]; 2] = Default::default();
        for step in 0..warmup + measured {
            for (scene, _) in &mut sides {
                between(step, scene);
            }
            let order = if step % 2 == 0 { [0, 1] } else { [1, 0] };
            for side in order {
                let (scene, run) = &mut sides[side];
                let elapsed = timed(*run, scene);
                if step >= warmup {
                    samples[side][step % 2].push(elapsed);
                }
            }
        }
        let [(first, _), (second, _)] = sides;
        (samples, [first, second])
    }

    fn report(name: &str, labels: [&str; 2], samples: &mut [[Vec<Duration>; 2]; 2]) {
        let [first, second] = samples;
        for (parity, (first, second)) in first.iter_mut().zip(second.iter_mut()).enumerate() {
            let before = median(first);
            let after = median(second);
            eprintln!(
                "{name}, {} ticks: median {} {before:?}, {} {after:?} ({})",
                if parity == 0 { "even" } else { "odd" },
                labels[0],
                labels[1],
                change(after, before)
            );
        }
        let total = |samples: &[Vec<Duration>; 2]| samples.iter().flatten().sum::<Duration>();
        let (before, after) = (total(&samples[0]), total(&samples[1]));
        eprintln!(
            "{name}, all ticks: total {} {before:?}, {} {after:?} ({})",
            labels[0],
            labels[1],
            change(after, before)
        );
    }

    // 侦测器：改前 / 改后两条驱动齐步走，三组。
    // Observers: the drivers before and after in lockstep, three times.
    let mut samples: [[Vec<Duration>; 2]; 2] = Default::default();
    for _ in 0..3 {
        let (run, _) = lockstep(
            [(observers(false), original), (observers(false), segmented)],
            20,
            400,
            |_, _| {},
        );
        for side in 0..2 {
            for parity in 0..2 {
                samples[side][parity].extend(&run[side][parity]);
            }
        }
    }
    let pending = observers(false).region.block_ticks.pending().count();
    report(
        &format!("observers ({pending} pending at start)"),
        ["before", "after"],
        &mut samples,
    );

    // 水：同上，每 32 刻两边一起放下 / 拿走水源（不计时）；前两个周期有区块生成和光照这些
    // 一次性的活，不计。
    // Water: as above, both sides place / remove the sources every 32 ticks (untimed); the
    // first two cycles carry one-off chunk and light work and are not counted.
    let water_sides: [fn(&mut Scene); 2] = match std::env::var("BENCH_WATER_SIDES").as_deref() {
        // 同一条驱动放两边，看齐步走本身的偏差有多大。
        // The same driver on both sides, to see how much bias the lockstep itself has.
        Ok("aa") => [original, original],
        Ok("swapped") => [segmented, original],
        _ => [original, segmented],
    };
    let (mut samples, scenes) = lockstep(
        [(scene(), water_sides[0]), (scene(), water_sides[1])],
        128,
        640,
        |step, scene| {
            if step % 32 == 0 {
                toggle_water(scene, step % 64 == 0);
            }
        },
    );
    assert_eq!(
        scenes[0].region.block_ticks.pending_fluids().count(),
        scenes[1].region.block_ticks.pending_fluids().count(),
        "both sides did the same work"
    );
    report("water (400 sources)", ["before", "after"], &mut samples);

    // 命令方块：两边都是改后的驱动，一边多一个每刻都到期的自动循环命令方块。
    // Command block: the segmented driver on both sides, one with a command block due every tick.
    let mut samples: [[Vec<Duration>; 2]; 2] = Default::default();
    for _ in 0..3 {
        let (run, mut scenes) = lockstep(
            [(observers(false), segmented), (observers(true), segmented)],
            20,
            400,
            |_, _| {},
        );
        let ran = total(&mut scenes[1]);
        assert_eq!(ran, 420, "the command block ran every tick");
        for side in 0..2 {
            for parity in 0..2 {
                samples[side][parity].extend(&run[side][parity]);
            }
        }
    }
    report(
        "observers plus a due command block",
        ["without", "with"],
        &mut samples,
    );
}

#[test]
fn queued_settings_stop_a_conditional_chain_on_a_repeated_set() {
    for (line, key) in [
        ("difficulty hard", "commands.difficulty.failure"),
        ("time set 123", "commands.time.set.already_at_time"),
        ("gamerule random_tick_speed 7", "commands.gamerule.not_set"),
    ] {
        let mut scene = scene();
        scene.run("setblock 2 -60 2 command_block[facing=east]");
        scene.run("setblock 3 -60 2 chain_command_block[facing=east]");
        scene.run("setblock 4 -60 2 chain_command_block[facing=east,conditional=true]");
        edit(
            &mut scene,
            at(2, 2),
            line,
            CommandBlockMode::Redstone,
            false,
        );
        edit(&mut scene, at(3, 2), line, CommandBlockMode::Sequence, true);
        edit_with(
            &mut scene,
            at(4, 2),
            "setblock 5 -60 2 stone",
            CommandBlockMode::Sequence,
            true,
            true,
        );
        scene.run("setblock 1 -60 2 redstone_block");
        scene.region.advance_tick();
        let mut effects = Vec::new();
        crate::interaction::run_block_ticks(
            &mut GlobalPort::Queued(&mut effects),
            &mut scene.region,
        );
        let check = |scene: &Scene| {
            assert_eq!(
                [2, 3, 4].map(|x| record(scene, at(x, 2)).success_count),
                [1, 0, 0],
                "{line}"
            );
            assert!(!record(scene, at(4, 2)).condition_met);
            assert_eq!(block(scene, at(5, 2)), blocks::AIR);
            assert!(
                last_output(scene, at(3, 2)).is_some_and(|text| text.contains(key)),
                "{line}"
            );
        };
        check(&scene);
        crate::global_port::apply_all(
            &mut scene.global,
            &mut crate::command::CommandWorld::single(&mut scene.region),
            effects,
        );
        check(&scene);
    }
}

#[test]
fn queued_settings_preview_store_and_correct_after_another_write() {
    for (line, initial, final_value) in [
        (
            "execute store success score #test result run difficulty easy",
            0,
            1,
        ),
        (
            "execute store success score #test result run difficulty hard",
            1,
            0,
        ),
        (
            "execute store result score #test result run difficulty hard",
            0,
            0,
        ),
        (
            "execute store result score #test result run weather rain",
            -1,
            -1,
        ),
        (
            "execute store result score #test result run time set 123",
            123,
            123,
        ),
        (
            "execute store result score #test result run gamerule random_tick_speed 7",
            7,
            7,
        ),
    ] {
        let mut scene = scene();
        let pos = at(2, 2);
        scene.run("setblock 2 -60 2 command_block[facing=east]");
        edit(&mut scene, pos, line, CommandBlockMode::Redstone, false);
        scene.run("setblock 1 -60 2 redstone_block");
        scene.region.advance_tick();
        let mut effects = Vec::new();
        crate::interaction::run_block_ticks(
            &mut GlobalPort::Queued(&mut effects),
            &mut scene.region,
        );
        let score = |scene: &Scene| {
            scene
                .region
                .global
                .scoreboard
                .score_value("#test", "result")
        };
        assert_eq!(score(&scene), Some(initial), "{line}");
        assert_eq!(
            scene.global.scoreboard().score_value("#test", "result"),
            None
        );
        let mut rest = Vec::new();
        let held: Vec<_> = effects
            .into_iter()
            .filter_map(|effect| crate::global_port::FunctionWrite::take(effect, &mut rest, false))
            .collect();
        scene.global.publish(&mut scene.region);
        for write in &held {
            write.replay(&mut scene.region);
        }
        assert_eq!(score(&scene), Some(initial), "{line}");
        if line.ends_with("time set 123") {
            assert_eq!(scene.region.global.clock.total_ticks, 123);
        }
        scene
            .global
            .set_difficulty(crate::world_state::Difficulty::Hard);
        crate::global_port::apply_all(
            &mut scene.global,
            &mut crate::command::CommandWorld::single(&mut scene.region),
            held.into_iter()
                .map(crate::global_port::FunctionWrite::into_effect)
                .collect(),
        );
        assert_eq!(score(&scene), Some(final_value), "{line}");
        assert_eq!(
            record(&scene, pos).success_count,
            i32::from(!line.ends_with("difficulty hard")),
            "{line}"
        );
    }
}

#[test]
fn queued_settings_seed_is_visible_in_storage_before_handback() {
    use mc_bamboo_nbt::Tag;
    let mut scene = scene();
    scene.global.state_mut().seed = 0x1_ffff_fffe;
    scene.global.publish(&mut scene.region);
    scene.run("setblock 2 -60 2 command_block[facing=east]");
    let pos = at(2, 2);
    edit(
        &mut scene,
        pos,
        "execute store result storage minecraft:t value int 1 run seed",
        CommandBlockMode::Redstone,
        false,
    );
    scene.run("setblock 1 -60 2 redstone_block");
    scene.region.advance_tick();
    let mut effects = Vec::new();
    crate::interaction::run_block_ticks(&mut GlobalPort::Queued(&mut effects), &mut scene.region);
    let expected = Tag::Compound(vec![("value".into(), Tag::Int(-2))]);
    assert_eq!(
        scene.region.global.command_storage.get("minecraft:t"),
        expected
    );
    assert!(last_output(&scene, pos).is_some_and(|text| text.contains("commands.seed.success")));
    crate::global_port::apply_all(
        &mut scene.global,
        &mut crate::command::CommandWorld::single(&mut scene.region),
        effects,
    );
    assert_eq!(scene.global.command_storage.get("minecraft:t"), expected);
}
