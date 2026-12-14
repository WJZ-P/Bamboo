//! `/advancement grant|revoke <玩家> only|from|through|until|everything [判据]`。
//!
//! 语法、反馈和返回值照官方 `AdvancementCommands`。范围是 `Players`：只读改玩家的
//! 进度状态和出站链路，不碰方块或实体，借岛规划器按实际读写把它归到玩家类。

use mc_bamboo_advancements::AdvancementTree;
use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_protocol::text::{Component, TranslateArg};

use crate::command::CommandWorld;
use crate::{
    advancements,
    command::{
        feedback::{self, CommandFail, fail, fail_with},
        players, select,
    },
    inbound::PlayerId,
};

/// 官方 `AdvancementCommands` 的五种范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Only,
    From,
    Through,
    Until,
    Everything,
}

impl Mode {}

/// 官方 26.3 `AdvancementCommands$Action` 拼出来的 24 个反馈键。
/// 键形如 `commands.advancement.<action>.<进度数>.to.<玩家数>.<结果>`：
/// 进度数是 `criterion`（单判据）/ `one`（单个进度）/ `many`，
/// 玩家数是 `one` / `many`，结果是 `success` / `failure`。
fn feedback_key(
    grant: bool,
    one_player: bool,
    amount: FeedbackAmount,
    success: bool,
) -> &'static str {
    const KEYS: [[[[&str; 2]; 2]; 3]; 2] = [
        // grant
        [
            // criterion（单判据）
            [
                [
                    "commands.advancement.grant.criterion.to.one.failure",
                    "commands.advancement.grant.criterion.to.one.success",
                ],
                [
                    "commands.advancement.grant.criterion.to.many.failure",
                    "commands.advancement.grant.criterion.to.many.success",
                ],
            ],
            // one（单个进度）
            [
                [
                    "commands.advancement.grant.one.to.one.failure",
                    "commands.advancement.grant.one.to.one.success",
                ],
                [
                    "commands.advancement.grant.one.to.many.failure",
                    "commands.advancement.grant.one.to.many.success",
                ],
            ],
            // many（多个进度）
            [
                [
                    "commands.advancement.grant.many.to.one.failure",
                    "commands.advancement.grant.many.to.one.success",
                ],
                [
                    "commands.advancement.grant.many.to.many.failure",
                    "commands.advancement.grant.many.to.many.success",
                ],
            ],
        ],
        // revoke
        [
            [
                [
                    "commands.advancement.revoke.criterion.to.one.failure",
                    "commands.advancement.revoke.criterion.to.one.success",
                ],
                [
                    "commands.advancement.revoke.criterion.to.many.failure",
                    "commands.advancement.revoke.criterion.to.many.success",
                ],
            ],
            [
                [
                    "commands.advancement.revoke.one.to.one.failure",
                    "commands.advancement.revoke.one.to.one.success",
                ],
                [
                    "commands.advancement.revoke.one.to.many.failure",
                    "commands.advancement.revoke.one.to.many.success",
                ],
            ],
            [
                [
                    "commands.advancement.revoke.many.to.one.failure",
                    "commands.advancement.revoke.many.to.one.success",
                ],
                [
                    "commands.advancement.revoke.many.to.many.failure",
                    "commands.advancement.revoke.many.to.many.success",
                ],
            ],
        ],
    ];
    KEYS[usize::from(!grant)][amount as usize][usize::from(!one_player)][usize::from(success)]
}

#[derive(Debug, Clone, Copy)]
#[repr(u8)]
enum FeedbackAmount {
    Criterion = 0,
    One = 1,
    Many = 2,
}

/// 选出这次命令要动的进度下标。
fn selected(tree: &AdvancementTree, mode: Mode, target: usize) -> Vec<usize> {
    let mut ancestors = Vec::new();
    let mut current = Some(target);
    while let Some(index) = current {
        ancestors.push(index);
        current = tree.nodes[index].parent;
    }
    let descendants = |root: usize| -> Vec<usize> {
        let mut result = Vec::new();
        let mut stack = vec![root];
        while let Some(index) = stack.pop() {
            result.push(index);
            stack.extend(tree.nodes[index].children.iter().copied());
        }
        result
    };
    // 官方 `AdvancementCommands$Mode` 的 parents / children 两个布尔：
    // ONLY(0,0)、FROM(0,1)、UNTIL(1,0)、THROUGH(1,1)、EVERYTHING(1,1，但根节点是树根)。
    // parents 是「从目标向上一路到根」，children 是「从目标向下整棵子树」；
    // EVERYTHING 从根开始，等价于整棵树。
    match mode {
        Mode::Only => vec![target],
        Mode::From => descendants(target),
        Mode::Through => {
            let mut result = ancestors.iter().skip(1).rev().copied().collect::<Vec<_>>();
            result.extend(descendants(target));
            result
        }
        Mode::Until => ancestors,
        Mode::Everything => (0..tree.nodes.len()).collect(),
    }
}

/// 解析 `advancement` 参数：完整标识符字符串。
fn advancement_id(parsed: &ParsedCommand) -> Result<String, CommandFail> {
    parsed
        .get("advancement")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| fail("command.failed"))
}

/// 官方 `AdvancementCommands.grant/revoke`：返回改动的判据数量。
pub(crate) fn apply(
    port: &mut crate::global_port::GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    apply_inner(port, region, source, parsed, true)
}

fn apply_inner(
    port: &mut crate::global_port::GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    parsed: &ParsedCommand,
    grant: bool,
) -> Result<(), CommandFail> {
    let definitions = region.global.data.advancements.clone();
    let tree = definitions.tree();
    let selector = parsed
        .get("target")
        .and_then(Value::as_entity)
        .ok_or_else(|| fail("command.failed"))?;
    let targets = select::players(region, source, players::level_of(region, source), selector)?;
    // 字面量节点不进 `parsed.arguments`，只能从解析出的节点链里找。
    let nodes = crate::command::commands().graph.clone();
    let literals_on_path: Vec<&str> = parsed
        .nodes
        .iter()
        .filter_map(|&node| match &nodes.node(node).kind {
            mc_bamboo_command::NodeKind::Literal(name) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    let mode = ["only", "from", "through", "until", "everything"]
        .iter()
        .find(|name| literals_on_path.contains(name))
        .and_then(|name| match *name {
            "only" => Some(Mode::Only),
            "from" => Some(Mode::From),
            "through" => Some(Mode::Through),
            "until" => Some(Mode::Until),
            "everything" => Some(Mode::Everything),
            _ => None,
        })
        .unwrap_or(Mode::Everything);
    let criterion = parsed
        .get("criterion")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let root = match mode {
        Mode::Everything => None,
        _ => {
            let id = advancement_id(parsed)?;
            // 官方 `ResourceKeyArgument.getAdvancement`：参数是带命名空间的完整标识符。
            // Official `ResourceKeyArgument.getAdvancement`: the argument is the full
            // identifier with its namespace.
            let index = tree.index(&id).ok_or_else(|| {
                let full = if id.contains(':') {
                    id.clone()
                } else {
                    format!("minecraft:{id}")
                };
                fail_with("advancement.advancementNotFound", [full.into()])
            })?;
            Some(index)
        }
    };
    let indices: Vec<usize> = match root {
        Some(index) => selected(tree, mode, index),
        None => (0..tree.nodes.len()).collect(),
    };
    // 官方 `performCriterion` 先看这个进度有没有这个判据，没有就直接失败，谁都不动。
    // Official `performCriterion` first checks that the advancement has this criterion and
    // fails without touching anybody when it does not.
    if let (Some(index), Some(criterion)) = (root, &criterion)
        && !tree.nodes[index]
            .advancement
            .criteria
            .iter()
            .any(|(name, _)| name == criterion)
    {
        return Err(fail_with(
            "commands.advancement.criterionNotFound",
            [
                advancements::name_component(tree, index).into(),
                criterion.clone().into(),
            ],
        ));
    }
    // 官方 `CommandResponseTracker`：每个玩家记一个值（这个玩家身上变了的进度数，单判据时
    // 是 0 或 1），`total` 是它们的和，`changed` 是值不是 0 的玩家。
    //
    // Official `CommandResponseTracker`: one value per player (the number of advancements
    // that changed for that player, 0 or 1 for a single criterion); `total` is their sum
    // and `changed` holds the players whose value is not 0.
    let mut total = 0usize;
    let mut changed_players: Vec<PlayerId> = Vec::new();
    for target in &targets {
        let mut value = 0usize;
        for &index in &indices {
            let r: &mut crate::region::Region = region;
            let Some(player) = r.players.get_mut(target) else {
                continue;
            };
            let was_done = player
                .advancements
                .progress
                .get(&index)
                .is_some_and(|p| p.is_done());
            let names: Vec<String> = tree.nodes[index]
                .advancement
                .criteria
                .iter()
                .map(|(name, _)| name.clone())
                .filter(|name| criterion.as_ref().is_none_or(|only| only == name))
                .collect();
            // 官方 `Action.perform` 按「玩家 × 进度」计数：这一项有任何判据变了就算一次
            // （`performCriterion` 只有一个判据，也就是按玩家计）。
            // Official `Action.perform` counts per (player, advancement): one whenever any
            // criterion of it changed (`performCriterion` has a single criterion, so it
            // counts per player).
            let mut changed = false;
            for name in names {
                if grant {
                    changed |= advancements::award_criterion(
                        &r.extended_hooks,
                        &mut r.plugins,
                        r.global.time.0,
                        player,
                        tree,
                        index,
                        &name,
                    );
                } else {
                    changed |= player.advancements.revoke(tree, index, &name);
                }
            }
            if changed {
                value += 1;
                if grant
                    && !was_done
                    && player
                        .advancements
                        .progress
                        .get(&index)
                        .is_some_and(|p| p.is_done())
                {
                    crate::advancement_rewards::grant_in(port, region, *target, index);
                }
            }
        }
        total += value;
        if value != 0 {
            changed_players.push(*target);
        }
    }
    let amount = if criterion.is_some() {
        FeedbackAmount::Criterion
    } else if indices.len() == 1 {
        FeedbackAmount::One
    } else {
        FeedbackAmount::Many
    };
    // 前面的参数照官方各个 `Action` 反馈的顺序：单判据是 (判据, 进度名)，单个进度是
    // (进度名)，多个进度是 (选中的进度数)。
    //
    // The leading arguments follow the official `Action` messages: (criterion, advancement
    // name) for a single criterion, (advancement name) for one advancement and (number of
    // selected advancements) for several.
    let leading = |tree: &AdvancementTree| -> Vec<TranslateArg> {
        match (&criterion, amount) {
            (Some(criterion), _) => vec![
                criterion.clone().into(),
                advancements::name_component(tree, indices[0]).into(),
            ],
            (None, FeedbackAmount::One) => {
                vec![advancements::name_component(tree, indices[0]).into()]
            }
            (None, _) => vec![(indices.len() as i32).into()],
        }
    };
    // 最后一个参数：恰好一个玩家时是这个玩家的名字，否则是玩家数。失败时数的是全部目标
    // （官方 `ElementType.ANY`），成功时只数有改动的玩家（`NON_ZERO`）。
    //
    // The last argument: the player's name when there is exactly one, otherwise the
    // number of players. A failure counts every target (official `ElementType.ANY`), a
    // success only the players that changed (`NON_ZERO`).
    let counted: &[PlayerId] = if total == 0 {
        &targets
    } else {
        &changed_players
    };
    let one_player = counted.len() == 1;
    let mut values = leading(tree);
    values.push(if one_player {
        Component::text(
            region
                .players
                .get(&counted[0])
                .map(|player| player.name.clone())
                .unwrap_or_default(),
        )
        .into()
    } else {
        (counted.len() as i32).into()
    });
    if total == 0 {
        return Err(fail_with(
            feedback_key(grant, one_player, amount, false),
            values,
        ));
    }
    let message = Component::translate(feedback_key(grant, one_player, amount, true), values);
    feedback::success(region, source, message, true);
    // 官方 `perform` / `performCriterion` 返回上面数出来的 `totalValue`。
    // Official `perform` / `performCriterion` return the `totalValue` counted above.
    feedback::set_count(total);
    Ok(())
}

/// `/advancement revoke` 的入口：和 grant 共用逻辑，只把 grant 标记翻过来。
pub(crate) fn revoke(
    port: &mut crate::global_port::GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    apply_inner(port, region, source, parsed, false)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::packets::play::clientbound;
    use mc_bamboo_nbt::Tag;
    use mc_bamboo_protocol::components::cursor::Cursor;

    use crate::world::tests::{Client, Harness, frames_with_id};

    fn run(server: &mut Harness, client: &Client, text: &str) {
        server.request(
            client,
            mc_bamboo_protocol::packet::play::PlayRequest::ChatCommand {
                command: text.to_owned(),
                signed: None,
            },
        );
        server.tick();
    }

    /// 把组件写成「键(参数, …)」，文本和数字原样，子组件接在后面。
    ///
    /// Render a component as "key(argument, …)", text and numbers as they are and
    /// children appended.
    fn show(tag: &Tag) -> String {
        match tag {
            Tag::String(text) => text.clone(),
            Tag::Int(number) => number.to_string(),
            Tag::Compound(entries) => {
                let find = |name: &str| {
                    entries
                        .iter()
                        .find(|(key, _)| key == name)
                        .map(|(_, value)| value)
                };
                let mut out = match (find("translate"), find("text")) {
                    (Some(Tag::String(key)), _) => {
                        let arguments = match find("with") {
                            Some(Tag::List(arguments)) => {
                                arguments.iter().map(show).collect::<Vec<_>>().join(", ")
                            }
                            _ => String::new(),
                        };
                        format!("{key}({arguments})")
                    }
                    (None, Some(text)) => show(text),
                    _ => "?".to_owned(),
                };
                if let Some(Tag::List(children)) = find("extra") {
                    for child in children {
                        out.push_str(&show(child));
                    }
                }
                out
            }
            _ => "?".to_owned(),
        }
    }

    /// 这个客户端收到的系统消息，每条一行。
    ///
    /// The system messages this client received, one per entry.
    fn feedback(client: &Client) -> Vec<String> {
        frames_with_id(&client.take_frames(), clientbound::SYSTEM_CHAT)
            .into_iter()
            .map(|frame| {
                let tag = Cursor::new(&frame.body)
                    .nbt_tag()
                    .expect("系统消息是合法组件");
                show(&tag)
            })
            .collect()
    }

    fn two_players() -> (Harness, Client, Client) {
        let mut server = Harness::new(2);
        let first = server.join_and_settle("Kitten");
        let second = server.join_and_settle("Puppy");
        server
            .region()
            .players
            .get_mut(&first.id)
            .expect("玩家应该在世界里")
            .permission_level = 2;
        // 关掉完成公告，系统消息里只剩命令反馈。
        // Turn the completion announcement off so that only command feedback is left.
        server.world.master.global.rules_mut().assign(
            mc_bamboo_data::gamerules::SHOW_ADVANCEMENT_MESSAGES,
            "false",
        );
        server.tick();
        first.take_frames();
        second.take_frames();
        (server, first, second)
    }

    const TITLE: &str = "chat.square_brackets(advancements.story.root.title())";

    /// 一个玩家：进度名和玩家名都报，失败也一样；找不到的判据和进度各有自己的失败。
    ///
    /// One player: the advancement name and the player name are both reported, failures
    /// included; a missing criterion and a missing advancement have their own failures.
    #[test]
    fn one_player_feedback_names_the_advancement_and_the_player() {
        let (mut server, first, _second) = two_players();
        run(
            &mut server,
            &first,
            "advancement grant @s only minecraft:story/root",
        );
        assert_eq!(
            feedback(&first),
            [format!(
                "commands.advancement.grant.one.to.one.success({TITLE}, Kitten)"
            )]
        );
        run(
            &mut server,
            &first,
            "advancement grant @s only minecraft:story/root",
        );
        assert_eq!(
            feedback(&first),
            [format!(
                "commands.advancement.grant.one.to.one.failure({TITLE}, Kitten)"
            )]
        );
        run(
            &mut server,
            &first,
            "advancement revoke @s only minecraft:story/root crafting_table",
        );
        assert_eq!(
            feedback(&first),
            [format!(
                "commands.advancement.revoke.criterion.to.one.success(crafting_table, {TITLE}, Kitten)"
            )]
        );
        run(
            &mut server,
            &first,
            "advancement revoke @s only minecraft:story/root crafting_table",
        );
        assert_eq!(
            feedback(&first),
            [format!(
                "commands.advancement.revoke.criterion.to.one.failure(crafting_table, {TITLE}, Kitten)"
            )]
        );
        run(
            &mut server,
            &first,
            "advancement grant @s only minecraft:story/root nope",
        );
        assert_eq!(
            feedback(&first),
            [format!(
                "commands.advancement.criterionNotFound({TITLE}, nope)"
            )]
        );
        run(
            &mut server,
            &first,
            "advancement grant @s only minecraft:nope",
        );
        assert_eq!(
            feedback(&first),
            ["advancement.advancementNotFound(minecraft:nope)"]
        );
        run(
            &mut server,
            &first,
            "advancement revoke @s until minecraft:story/mine_stone",
        );
        assert_eq!(
            feedback(&first),
            ["commands.advancement.revoke.many.to.one.failure(2, Kitten)"]
        );
    }

    /// 两个玩家：成功时只数有改动的玩家，只有一个有改动就报这个玩家的名字；失败时数全部
    /// 目标。
    ///
    /// Two players: a success counts only the players that changed and names the player
    /// when there is just one; a failure counts every target.
    #[test]
    fn several_players_are_counted_by_who_changed() {
        let (mut server, first, _second) = two_players();
        run(
            &mut server,
            &first,
            "advancement grant Puppy only minecraft:story/root",
        );
        assert_eq!(
            feedback(&first),
            [format!(
                "commands.advancement.grant.one.to.one.success({TITLE}, Puppy)"
            )]
        );
        // Puppy 已经有了，只有 Kitten 变。
        // Puppy already has it, so only Kitten changes.
        run(
            &mut server,
            &first,
            "advancement grant @a only minecraft:story/root",
        );
        assert_eq!(
            feedback(&first),
            [format!(
                "commands.advancement.grant.one.to.one.success({TITLE}, Kitten)"
            )]
        );
        run(
            &mut server,
            &first,
            "advancement grant @a only minecraft:story/root",
        );
        assert_eq!(
            feedback(&first),
            [format!(
                "commands.advancement.grant.one.to.many.failure({TITLE}, 2)"
            )]
        );
        run(
            &mut server,
            &first,
            "advancement revoke @a only minecraft:story/root",
        );
        assert_eq!(
            feedback(&first),
            [format!(
                "commands.advancement.revoke.one.to.many.success({TITLE}, 2)"
            )]
        );
        run(
            &mut server,
            &first,
            "advancement grant @a only minecraft:story/root crafting_table",
        );
        assert_eq!(
            feedback(&first),
            [format!(
                "commands.advancement.grant.criterion.to.many.success(crafting_table, {TITLE}, 2)"
            )]
        );
        run(
            &mut server,
            &first,
            "advancement grant @a only minecraft:story/root crafting_table",
        );
        assert_eq!(
            feedback(&first),
            [format!(
                "commands.advancement.grant.criterion.to.many.failure(crafting_table, {TITLE}, 2)"
            )]
        );
        run(
            &mut server,
            &first,
            "advancement revoke @a until minecraft:story/mine_stone",
        );
        assert_eq!(
            feedback(&first),
            ["commands.advancement.revoke.many.to.many.success(2, 2)"]
        );
        run(
            &mut server,
            &first,
            "advancement revoke @a until minecraft:story/mine_stone",
        );
        assert_eq!(
            feedback(&first),
            ["commands.advancement.revoke.many.to.many.failure(2, 2)"]
        );
    }
}
